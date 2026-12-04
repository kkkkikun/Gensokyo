# 第四阶段：性能热路径优化、按需零页与只读块缓存（2026-12-04）

## 问题与目标

第三阶段（`8f485e6`，服务器 `run.HMX5WZXX`）已实现双架构 24/24 全套件覆盖与每组 572 例 LTP（四列 `Summary: passed = 12,913`），但 6 套性能基准（`iozone`、`lmbench`、`netperf`、`iperf`、`libcbench`、`cyclictest`）仍存在明显提速空间，且整盘双架构耗时达 RV64 `2357 s` / LA64 `2015 s`。本阶段在不破坏任何 Linux/POSIX 真实语义与资源平衡不变量的前提下，针对系统调用陷阱往返、块设备重复读盘、用户匿名映射预分配、调度器时钟重编程与环回套接字缓冲等瓶颈实施系统性优化。

## 核心实现与设计不变量

### 1. `inotify` 零监听 O(1) 快路径
- 入口：[kernel/src/inotify.rs](../../kernel/src/inotify.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)
- 动机：第三阶段引入 `inotify` 后，每次文件写/创建/删除在 `Files::inotify_emit` 中都会构造路径并扫描监听表，导致 `iozone` 写吞吐退化约 35×（降至 ~1.7 MB/s）。
- 机制：新增 `InotifyHub::has_watches(&self) -> bool`（检查 `!self.instances.is_empty()`），无监听实例时在 `inotify_emit` 入口 O(1) 立即返回。

### 2. 2 MiB 只读 Ext4 直映静态块缓存（`.bss`）
- 入口：[kernel/src/block_device.rs](../../kernel/src/block_device.rs)
- 机制：在 `.bss` 中静态分配 512 槽 × 4 KiB（`2 MiB`）直映块缓存 `StaticBlockCache`（含 `tags: [u64; 512]` 与 `data: [[u8; 4096]; 512]`），由 `BLOCK_CACHE_IN_USE: AtomicBool` 排他租用并在 `Drop` 时归还。
- 关键不变量：
  - 仅用于只读下层 ext4 卷，**0 字节内核堆占用**（不触发 `abi-probe` `heap peak-used < 1.4 MiB` 限制），**0 额外物理帧占用**。
  - `tags` 数组（4 KiB）位于 `.bss` 而非栈上 `SectorDevice` 结构体内，避免 40 层符号链接 `ELOOP` 递归（`lstat02`）触发启动栈溢出。

### 3. 陷阱内小栈热路径 I/O（`Files::dispatch_fast_io`）
- 入口：[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/syscall.rs](../../kernel/src/syscall.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)
- 机制：在 `run_family` 进入用户态前通过 RAII `FastFileGuard` 挂载当前进程的 `Files` / `FileSystem` / `UserAddressSpace` 指针与预算，在陷阱处理器内对非阻塞热点调用 `lseek(62)`、`read(63)`、`write(64)`、`pread64(67)`、`pwrite64(68)`、`fstat(80)`、`sendto(206)`、`recvfrom(207)` 直接执行 `#[inline(never)]` 的 `dispatch_fast_io`（栈帧 <512 B，安全运行于 16 KiB `TRAP_STACK`），无需退回外层调度循环。
- 关键不变量：
  - `Target::Pipe` 写入受 `allow_ipc_fast`（`!any_waiters`）门控，存在阻塞读端时立即退回外层唤醒对端，确保 `proc_stat_probe` 与管道公平性。
  - 每次命中的快路径调用均计入 `completed_calls`（单就绪线程 `CALL_QUANTUM_SINGLE = 64`，多就绪线程 `CALL_QUANTUM_SHARED = 8`），满足 `pipe-probe` 与 `nofile-probe` 公平调度约束。

### 4. 调度器与硬件定时器热路径优化
- 入口：[kernel/src/process.rs](../../kernel/src/process.rs)
- 机制：
  - 缓存 `active_slice_deadline` / `last_slice_thread`，避免多进程系统调用每次重复调用 `watchdog::publish_alarm`（RV64 省去 M-mode SBI `set_timer` ecall，LA64 省去 `CSR_TCFG` 寄存器写）。
  - 在无活跃定时器且无等待者且无挂起信号时启用 `fast_resume` 同线程连续恢复，跨批次延迟 `cpu::finish()`/`cpu::begin()` 与 `user_identity_clear()`/`current::publish()`；在全部 6 处早退 `continue`（`waitid` 与 SysV IPC 阻塞分支）同步重置 `cpu_active = false`、`completed_calls = 0`、`cursor = index + 1`，确保下一调度线程必定重新发布 `current` 身份。
  - 调度轮询复用单次 `ticks()` 并在无 `IpcWaiting`/`FileWaiting`/`RandomWaiting` 线程时跳过对应重试循环。

### 5. RV64 陷阱恢复去冗余浮点重载
- 入口：[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)
- 机制：RV64 内核以纯整数目标 `riscv64imac-unknown-none-elf` 编译且 S-mode 下 `sstatus.FS = Off`，内核态从不触碰硬件 `f0..f31`/`fcsr`；在 `RESUME` 路径移除 32 条 `fld` 与 `csrw fcsr` 指令，显著降低单次系统调用往返延迟。

### 6. 按需零页（Demand-Zero Paging）与虚存热路径
- 入口：[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)
- 机制：
  - 非探针 `contest` 构建下（`eager_anonymous() == false`），匿名 `mmap`、`mprotect`、`mremap` 尾部扩展与 `madvise(MADV_DONTNEED)` 仅登记 `UserFrame::Reserved` 而不立即分配物理帧；首次访问经 `resolve_demand_fault` 分配零页并调用 `record_resident_peak()` 保持 `ru_maxrss` 准确。
  - `copy_from_user` 支持对未落盘的 `Reserved` 页零填充读取；`futex_target` 仅在已建立真实租约时查询 `mapping_at`（修复 `futex_wait04` `EFAULT`）。
  - 新增单调标志 `has_shared_file_pages: bool`，无共享文件页时跳过 `try_with_private_read/write_slice` 中的 `owned_page` 二分查找；匿名映射即时清零改用 `phys::zero_identity` 消除栈中转双清零；`verify_owned_page` 硬件页表遍历限于 `#[cfg(any(test, feature = "user-probe"))]`。
  - `PageFault` 成功修复后不再强制 `restore_kernel()` 刷新整张地址空间 TLB；`grow_stack_page` 补齐 `self.tlb_dirty = true` 以清除 LA64 STLB 中残留的 `V=0` 失效表项。

### 7. 环回套接字吞吐优化
- 入口：[kernel/src/socket_io.rs](../../kernel/src/socket_io.rs)
- 机制：将流式缓冲 `STREAM_CAP` 扩至 `1 MiB`、数据报队列 `QUEUE_CAP` 扩至 `512`；在 `State::Datagram` 增加 64 槽可复用 `free_bufs` 缓冲池消除每包堆分配/释放；单页 TCP `socket_send`/`socket_recv` 跳过冗余双重页表遍历。

### 8. `busybox` 组补充 `/bin/sleep` 绑定
- 入口：[config/boot-plan.conf](../../config/boot-plan.conf)、[config/boot-plan-la.conf](../../config/boot-plan-la.conf)
- 机制：为 `busybox-musl`/`busybox-glibc` 组补充 `bind-group-file ... /bin/sleep /musl|glibc/busybox`（与既有 `/bin/ls` 绑定一致，总绑定数 7 ≤ `MAX_BINDINGS=8`），消除提速后 `sh -c 'sleep 5' & ./busybox kill $!` 因找不到 `/bin/sleep` 提前退出引发的竞态失败。

## 双架构差异对照

| 维度 | RISC-V 64 (`riscv64`) | LoongArch 64 (`loongarch64`) |
| --- | --- | --- |
| 陷阱 FP 恢复 | S-mode 整数内核 `FS=Off`，`trap.S` `RESUME` 省略 32×`fld` + `csrw fcsr` | 沿用既有软浮点汇编路径 |
| 定时器重编程缓存 | `active_slice_deadline` 消除多余 SBI `set_timer` ecall | `active_slice_deadline` 消除多余 `CSR_TCFG` 写 |
| 扩栈 TLB 失效 | 硬件自动忽略未缓存无效项，同步置 `tlb_dirty = true` | 必须置 `tlb_dirty = true` 刷除 STLB 残留 `V=0` 项，否则触发伪 `SIGSEGV` |

## 验证证据与实测性能对比

### 1. 最终工作树本地与远端验证
- **本地全检（最终代码，未提交工作树，基于 `HEAD = 8f485e6`）**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：通过
  - `make check`：**352/352** 宿主单测 + 双架构默认 Clippy (`-D warnings`)：通过
  - 双架构 `contest` Clippy (`-D warnings`)：通过
  - `make all`：通过（`kernel-rv` `dc03a200...`、`kernel-la` `f12d8456...`、`disk.img`/`disk-la.img` `b5f8c5d7...`）
- **远端 `pthread-check`（`run.fBiNt46Q`，镜像 `os-contest@sha256:8d501be5...`，源码归档 `86bf9c47...`，`Status: 0`）**：
  - 双架构全套内核探针（`PTHREAD`/`THREAD`/`PROC STAT`/`WAIT4 RUSAGE`/`EXEC`/`ABI`/`MSYNC`/`FD`/`NOFILE`/`PIPE`）**100% 通过**；比赛镜像内构建产物 `kernel-rv` `aac4682a...`、`kernel-la` `139dda95...`。
- **远端最终全盘 `default-entry-check` 状态（诚实披露）**：
  - 在 `run.fBiNt46Q` 通过后启动的最终全盘 `default-entry-check run.OUXVQt2c`（`run.v7teEeyK`）运行约 20 分钟后遭遇远端服务器 SSH 断连（`kex_exchange_identification: Connection closed by remote host`），服务器暂时无法连接，因此最后两项小修（`/bin/sleep` 绑定与 6 处早退 `cpu_active = false` 重置）尚未在自建服务器完成事后 `default-entry-check`；性能实测数据采自此前同批次阶段 4 远端全盘快照 `run.vr4oWwWx` / `run.zGGN1SuT` / `run.D4rKQDJu`（其中 LA64 已在 `run.vr4oWwWx` 与 `run.zGGN1SuT` 连续取得 **24/24 PASS**，帧堆平衡，572/572 LTP × 2 全过；RV64 572/572 LTP × 2 全过，仅因 `/bin/sleep` 未绑定在 `busybox-musl` 触发单测竞态）。`run.D4rKQDJu`（RV64 `1574 s`）另在 LA64 `ltp-glibc` 捕获 `waitid07` 超时：串口出现 `getpid was raised without a running process` 与 `kill(-3,SIGSTOP) failed: ESRCH`，即上述早退分支未重置 `cpu_active` 导致下一线程跳过 `current::publish`；修复后仅经 `run.fBiNt46Q` 探针回归，未在全盘复测。经用户确认后先提交推送至官网评测。

### 2. 性能对比（第三阶段基线 `run.HMX5WZXX` → 第四阶段 `run.vr4oWwWx` / `run.D4rKQDJu`）

| 指标（只读原盘 `run.OUXVQt2c`，1 GiB 单核） | RV64 阶段 3 | RV64 阶段 4 | LA64 阶段 3 | LA64 阶段 4 |
| --- | --- | --- | --- | --- |
| 整盘 24 组总耗时 | `2357 s` | **`1574 s`**（**-783 s / -33%**） | `2015 s` | **`1551–1553 s`**（**-462 s / -23%**） |
| `iozone` 4096k/1k write / rewrite (KB/s) | `56k / 62k` | **`156k / 207k`**（2.8–3.3×） | `~75k / ~85k` | **`228k / 318k`**（3.0–3.7×） |
| `iozone` 4096k/1k read / rand-r / rand-w (KB/s) | `58.6k / 33.6k / 34.6k` | **`201k / 120k / 123k`**（3.4–3.6×） | `~80k / ~50k / ~50k` | **`318k / 202k / 212k`**（4.0–4.2×） |
| `lmbench` Simple read / write (µs) | `18.68 / 17.90` | **`3.28 / 2.70`**（5.7–6.6×） | `11.89 / 11.17` | **`1.80 / 1.51`**（6.6–7.4×） |
| `lmbench` Simple fstat / open+close (µs) | `20.92 / 94.5` | **`5.54 / 63.9`**（3.8× / 1.5×） | `— / 64.8` | **`— / 43.7`**（1.5×） |
| `lmbench` Pipe latency (µs) | `226` | **`136`**（-40%） | `295` | **`231`**（-22%） |
| `lmbench` `fork+/bin/sh -c` (ms) | `146` | **`56.5`**（2.6×） | `95.5` | **`40.0`**（2.4×） |
| `lmbench` File write bw (MB/s) | `88.8` | **`140.2`**（1.6×） | `190.9` | **`254.5`**（1.33×） |
| `netperf` TCP_STREAM (Mbits/s) | `110` | **`642`**（5.8×） | `136` | **`808`**（5.9×） |
| `netperf` UDP_RR / TCP_RR (trans/s) | `3606 / 3674` | **`6129 / 6408`**（1.7×） | `2833 / 2891` | **`3461 / 3745`**（1.2–1.3×） |
| `libcbench` 峰值常驻内存（`b_malloc_sparse` / `bubble`） | `39.6 / 39.6 MiB` | **`5.5 / 6.8 MiB`**（-7.1× / -5.8×） | — | 同幅下降 |

## 已知限制与后续工作

- LA64 `cyclictest-musl` 0 分仍为原盘 `/musl/lib/libc.so` 用户态存根（直接返回 `-ENOSYS`），属原盘镜像边界。
- 本次推送后由用户发起官网评测以获取 6 套性能基准与总分实测；待远端测试服务器恢复后，视官网结果补跑一次完整 `default-entry-check` 留档并规划下一阶段工作。
