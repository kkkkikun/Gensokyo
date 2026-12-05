# 第五阶段：性能二期优化（向量/大块快路径、轻量根切换、按需预取与实时调度修复，2026-12-05）

## 问题与目标

第四阶段（`a990882`）官网实测总分由 **`2339.21` 提升至 `2407.37`（`+68.16` 分）**，`basic`/`busybox`/`libctest`/`lua` 全满分、`ltp` 精确取得 `12,913`。对照完整串口（`run.D4rKQDJu`）与各套件榜单上限，发现 5 处高收益瓶颈：

1. **`iozone`（`99.52` / 天花板 `~159.6`）**：musl `fwrite`/`fread` 走 `writev`/`readv` 未进入陷阱内快路径（吞吐比 `write`/`read` 低 3.5×）；`pwritev`/`preadv` 未入快路径；RAMFS 顺序写每次扩展都在 `resize` 中先清零再立刻覆盖，且单页扩容创建临时 `Vec`；`iozone -t 4` 受 `CALL_QUANTUM_SHARED=8` 频繁切换刷 TLB。
2. **`lmbench`（`187.93` / 天花板 `~225`）与 `netperf`/`iperf`**：
   - LA64 `ActiveRoots` 每次进程切换调用冷启动 `paging::activate`，执行 `ibar 0`（冲刷整个 QEMU TCG 翻译缓存）与 11 次 CSR 写；RV64 每次切换执行双 `sfence.vma`。
   - LA64 `fstat` 走 `SYS_STATX(291)` (`AT_EMPTY_PATH`) 而非 `fstat(80)`，未能命中快路径（`14.35 µs` vs RV64 `5.54 µs`）。
   - `lmbench` `Protection fault`（`143.67 µs`）在捕获 `SIGSEGV` 前无条件执行 `restore_kernel()` 引发两次全 TLB 刷新。
3. **`libcbench`（`121.78`，较上轮 `-1.53`）**：按需零页单次缺页仅映射 1 页（4 KiB），导致 `b_malloc_big1/big2/bubble/sparse` 线性填充触发大量缺页 trap。
4. **`cyclictest`（`13.83`，较上轮 `-1.81`）**：`STRESS_P8` 下 400 个 `hackbench` `P:0` 进程在 `CALL_QUANTUM_SHARED=8` 与 `dispatch_fast_io` 突发下推迟实时线程唤醒与 `T: 1..7` 启动。

## 核心实现与关键不变量

1. **陷阱内快速 I/O 扩展**（[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/syscall.rs](../../kernel/src/syscall.rs)）：
   - 将 `readv(65)`、`writev(66)`、`preadv(69)`、`pwritev(70)`（`1..=4` 个 `iovec`，总长 ≤ 64 KiB）与 `statx(291)`（`AT_EMPTY_PATH` 且空路径）接入 `Files::dispatch_fast_io`。
   - 将普通文件 `read(63)`/`write(64)` 快路径扩至多页（≤ 64 KiB，零栈缓冲逐页直传，加速 `lmbench` 64 KiB 写带宽与非页对齐 stdio 缓冲），同时保持 `pread64(67)`/`pwrite64(68)` 单页限制以维护 `positioned-probe` 4096 B 有界短读写不变量。
   - 补齐 `pos + count > i64::MAX` 溢出回退与已写/已读 `done > 0` 时的 POSIX 短读写返回；`write_stat_bytes` 单页走一次页表遍历。
2. **RAMFS 顺序写热路径优化**（[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)）：
   - 新增 `resize_for_write`，仅在存在空洞（`write_start > old`）时清零 `[old, write_start)`，消除顺序追加写双倍内存带宽浪费。
   - `set_capacity` 在单页增长（`growth == 1`）时直接 `try_reserve(1)` + `push`，消除每 4 KiB 扩容一次临时堆 `Vec` 分配/释放。
3. **双架构轻量页表根切换与捕获 `SIGSEGV` 免刷 TLB**（[kernel/src/arch/loongarch64/paging.rs](../../kernel/src/arch/loongarch64/paging.rs)、[kernel/src/arch/riscv64/paging.rs](../../kernel/src/arch/riscv64/paging.rs)、[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)）：
   - 新增 `paging::switch_roots` 供已开启分页后的 `ActiveRoots` 切换使用：LA64 仅写 `PGDL`/`PGDH` + `invtlb 0`（移除 9 次冷启动 CSR 写与 `ibar 0`），`paging::flush()` 同步移除冗余 `ibar 0`（保留于 `flush_instructions()` 与冷启动 `activate()`）；RV64 改为单次 `csrw satp` + `sfence.vma`。
   - `UserEvent::PageFault` 仅在无法交付捕获信号、准备致命终止（`stop_process`）时才调用 `restore_kernel()`，消除捕获 `SIGSEGV` 的双次 TLB 刷新。
4. **按需零页 32 KiB 集群预取（Fault-Around）**（[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)）：
   - `resolve_demand_fault` 在修复缺页后，向前连续预填最多 7 个同权限的相邻 `UserFrame::Reserved` 匿名页（共 8 页 = 32 KiB，遇非 `Reserved`/不同权限/帧不足即停），将线性填充缺页 trap 数降低 8×，同时保持大稀疏预约的低内存占用。
5. **自适应调用时间片与实时唤醒保护**（[kernel/src/process.rs](../../kernel/src/process.rs)）：
   - 按就绪线程数分级：`ready_count <= 1` 为 `64`、`2..=8` 为 `32`（`iozone -t 4` 切换次数降为 1/4 且满足 `pipe-probe` 64 次内公平性）、`> 8`（`hackbench` 400 进程）降为 `4`。
   - 当存在处于等待/睡眠态的实时线程（`sched_priority > 0`）时，将 `P:0` 线程的陷阱内 `fast_budget` 设为 `0`，避免 `hackbench` 突发延迟 `cyclictest` 唤醒。

## 验证证据（基于 `HEAD = a990882` 未提交工作树）

- **本地工具链与单测**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：通过
  - `make check`：**352/352** 宿主单测 + 双架构默认 Clippy (`-D warnings`)：通过
  - 双架构 `contest` Clippy (`-D warnings`)：通过
  - `make all`：通过
- **本地串行轻量 QEMU 回归**（1 GiB 单核，只读临时盘）：
  - 双架构 `smoke` 核心项（RV64 + LA64 正常启动、分页别名/只读故障、堆 OOM、异常/断点/BSS 校验）：通过
  - RV64 核心用户态探针全过：`pipe-probe`、`nofile-probe`、`pthread-probe`、`contest-boot`（RV64）、`readv-probe`、`positioned-vector-probe`、`positioned-probe`、`fd-probe`、`msync-probe`、`abi-probe`、`wait-rusage-probe`、`exec-probe`、`proc-stat-probe`
- **已知限制（诚实披露）**：
  - 原自建远端服务器已不可恢复，备用外网 VPS 直连超时且未部署比赛镜像与 4 GB 官方盘；本地 WSL 无 `loongarch64-linux-gnu-gcc` 与完整 4 GB 官方原盘（`WeaveOS/sdcard-rv.img` 为 2.9 GB 截断镜像，内核正常拒绝），因此本阶段尚未在离线原盘完成 24 组完整 `default-entry-check`，LA64 侧主要经编译/Clippy/`smoke` 硬件分页启动验证，待用户审阅授权提交推送后由官网平台执行双架构全量实测。
