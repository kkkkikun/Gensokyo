# Phase 26：lmbench 专项突破（纯汇编极速直通、零 Unwind 陷内信号/单页 mprotect、非对齐 COW 管道与页内对齐）

- 日期：2026-12-14
- 基线代码：未提交工作树（`HEAD = 7789382`，基于 Phase 25 验收快照 `snapshot:run.ONYwilzU`，源码归档 `89862ad48128158678f923a0ba54be41fa64716353eacf449b921034fab51d16`）
- 最终候选状态：未提交工作树（`git diff -- kernel/src | sha256sum` = `a486743db717122eb5f61ab7ae5b9996d7a61ad0a6cc388b771bcaaa9136591d`；全量回归快照 `run.Bxke2qmf`，源码归档 `d4c114cbcd77e1bd8e54aaa2f05b4ede95cf4a209438ba10bc9e694f0944b061`）
- 固定镜像与工具链：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`rustc +nightly-2025-05-20`，QEMU 10.0.2（1 GiB RAM、`QEMU_SMP=1`、只读官方双盘资产 `run.FXpNzNAV`）

> 结论边界：本文中的 ABBA 比值与几何均值均为同机离线实测，不等于官网换算得分；最终官网得分仍需用户审阅并授权提交推送后由比赛平台实测。

---

## 1. 问题与目标

Phase 25 完成全量双架构 24 组回归（`run.ONYwilzU`，RV64 `1709 s`、LA64 `1675 s`，四列 LTP 合计 `20,171/0/0`，`balanced=true`）后，`lmbench` 仍有五大可观瓶颈：
1. **高频轻量系统调用与设备读写**：`getpid`/`getppid`/`gettid`、`/dev/null` 写与 `/dev/zero` 1 字节读仍走 Rust 全陷阱路径；
2. **信号与页保护故障路径**：`lat_sig catch` 与 `lat_sig prot` 每次迭代均触发多次 `run_family` 完整上下文 unwind/resume（`kill`、`SIGSEGV`、`mprotect`、`rt_sigreturn`），且 LA64 `glibc-la` 的 `Pagefaults on /var/tmp/XXX` 在 Phase 25 基线中稳定出现负数；
3. **LA64 `fork+exit`/`fork+execve` 与 `lat_mmap`**：LA64 `fork` 期间大范围 `invtlb` 与匿名/文件映射路径开销偏高，导致 `glibc-la fork+exit` 高达 ~4.9 ms、`lat_mmap 512k` 高达 ~330 µs；
4. **`bw_pipe` 与 `open/close`、`lat_fs`**：`bw_pipe` 使用 `malloc(65536)` 返回非页对齐缓冲区（`buf & 4095 == 16`），无法命中页对齐零拷贝 COW 管道；`openat` 每次均堆分配路径副本，且 RAMFS `O_CREAT`/`unlinkat` 走慢路径；
5. **QEMU TCG 4 KiB 代码页边界拆分**：Wave 1 实测暴露 RV64 `fast_copy_large` 的 256 B 循环跨 4 KiB 代码页边界被 TCG 拆分为 2 个 TB，拖累大块读写吞吐。

目标是在不破坏任何内核功能完整性、不放松检查断言与公平性前提下，对上述瓶颈实施系统性优化，推动 `lmbench` 朝官网 250 分目标大幅迈进。

---

## 2. 关键设计与不变量

### 2.1 双架构纯汇编极速直通（Wave 1）
- **实现入口**：`kernel/src/arch/riscv64/trap.S`、`kernel/src/arch/loongarch64/trap.S`、`kernel/src/user.rs`（`ExpressAsmCtx` 扩展 `cached_pid`/`cached_ppid`/`cached_tid`/`null_write_fd_mask`/`zero_read_fd_mask`）。
- **机制与不变量**：
  - 身份系统调用（`getpid(172)`/`getppid(173)`/`gettid(178)`）在 `trap.S` 直接返回缓存值，**不扣减 `asm.budget`**（因 Rust `syscall.rs` 同样陷内直返不回退 `run_family`，若耗尽预算会导致紧密 `lat_syscall null` 循环永久退化），由 `enabled != 0`、256 次 `watchdog_stride` 与硬件时钟中断保障抢占与看门狗安全。
  - `/dev/null` `write(64)`（`count <= 4096`，掩码命中且校验用户可读页）与 `/dev/zero` 1 字节 `read(63)` 在 `trap.S` 内联完成，按正常步长扣减预算与 `watchdog_stride`。
  - 全部汇编偏移均通过 `offset_of!` 在 `trap.rs` 静态绑定。

### 2.2 全量活跃 FP 支持的零 Unwind 陷内信号与单页 `mprotect`（Wave 1 + Wave 2）
- **实现入口**：`kernel/src/signal_frame.rs`（`TrapFpSnapshot`、`enter_in_trap`、`restore_in_trap`）、`kernel/src/arch/{riscv64,loongarch64}/user.rs`（`capture_trap_fp`）、`kernel/src/arch/{riscv64,loongarch64}/trap.rs`（`#[inline(never)]` `try_in_trap_signal_syscall`/`try_in_trap_fault_signal` 与 `fast_signal_resume_guard`）、`kernel/src/process.rs`（`try_fast_sigreturn`、`try_fast_self_kill`、`try_fast_mprotect`、`try_fast_fault_signal`）、`kernel/src/mm/user_vm.rs`（`protect_region` 单页快路径）、`kernel/src/arch/riscv64/paging.rs`（`flush_va`）。
- **机制与不变量**：
  - 仅在单线程切片、无待决未屏蔽信号、无自定义 `sigaltstack` 且预算非零时启用；任何不满足条件或处理函数修改了硬件 FP/`ucontext` FP 字段时无副作用回退 `run_family`。
  - `capture_trap_fp` 调用 `*_save_user_fp` 读取硬件活跃 FP 后，**立即恢复 `sstatus.FS = SSTATUS_FS_DIRTY`（RV64）或 `CSR_EUEN = CSR_EUEN_FPE`（LA64）**，确保陷内 `RESUME` 不关闭用户 FPU 且后续 unwind 仍准确保存硬件脏态。
  - `try_fast_self_kill` 同时覆盖 `kill(current_tgid, 0)`（POSIX 存在性检查，不发信号），保持 `lat_sig catch` 基准 `kill(me, 0)` 与 `kill(me, SIGUSR1)` 处于同一快速路径级别。
  - `protect_region` 对 `length == PAGE_SIZE` 走单次二分查找 + 就地 `remap_page` + 精准单页 VA 刷表（RV64 `sfence.vma va, asid`、LA64 `invtlb 0x5`；RV64 `PROT_NONE -> RW` 免 `sfence.vma`），并通过 `try_fast_mprotect` 在陷内直通且立即失效 `EXPRESS_ASM_CTX` 缓存用户页。
  - 两个陷内信号分发助手标注 `#[inline(never)]`，避免 280 字节 `TrapFpSnapshot` 膨胀 `handle_user_trap` 的公共栈帧。

### 2.3 非对齐匹配偏移零拷贝 COW 管道（Wave 2）
- **实现入口**：`kernel/src/pipe.rs`（`Ring::{cow_lead, cow_pages, cow_tail}`、`materialize_cow`、`try_write_cow`、`try_read_cow`）、`kernel/src/file.rs`。
- **机制与不变量**：将非页对齐大块管道写拆分为 `lead (< 4 KiB) + mid_pages (零拷贝 COW) + tail (< 4 KiB)`；读端偏移匹配且整块消费时直接零拷贝安装中间 COW 页并拷贝首尾零头，稳态 0 次 PTE 修改与 0 次 TLB 刷表；偏移不匹配或部分读通过 `materialize_cow` 按严格 FIFO 字节序透明回退。新增宿主单测 `unaligned_cow_pipe_roundtrip_and_fallback_materialization` 与 `single_page_protect_region_toggles_prot_none_and_rw`。

### 2.4 无分配 `openat` 路径共享、RAMFS `O_CREAT`/`unlinkat` 快路径与 `FsCred` 切片同步（Wave 1 + Wave 2）
- **实现入口**：`kernel/src/file.rs`（`NodePath::{Owned, Shared}`、`SliceLookup::resolve`、`dispatch_fast` 35/56）、`kernel/src/process.rs`（进入用户切片前同步 `files.set_cred(fs_cred, fsize_limit)`）。
- **机制与不变量**：
  - `openat(O_CREAT)` 在修改文件系统前先执行 `check_open_capacity_n_limited` 与 `stored_path` 预留，避免 `EMFILE`/`ENFILE`/`ENOMEM` 残留孤立 inode；创建后必须调用 `stamp_owner` 继承父目录 `S_ISGID`/属主。
  - 每次进入用户切片（`FastFileGuard::arm` 前）均同步 `process.cred` 与 `fsize` 限制到 `files.cred`，确保非 root 进程（`fsuid != 0`）与只读路径在 `openat`/`unlinkat` 快路径上严格回退到完整 DAC 校验。

### 2.5 QEMU TCG 4 KiB 页内对齐与空闲任务表堆回收（Wave 2）
- **实现入口**：`kernel/src/mm/phys.rs`（`copy_aligned_256` `.balign 512`、`copy_aligned_128`/`zero_aligned_128` `.balign 256`）、`kernel/src/arch/riscv64/trap.S`（`.balign 4096`）、`kernel/src/task/mod.rs`（`TaskTable::live` 首次 `spawn` 预分配 512 槽、`live_count == 0` 释放回堆）、`kernel/src/user.rs`（`diagnostics=true` 补齐 `UserEvent::PageFault` 故障诊断打印）。

### 2.6 双架构差异
- **RV64**：新增 `paging::flush_va(asid, va)`（`sfence.vma va, asid`），用于单页 `mprotect` 与 `resolve_cow_fault`；`PROT_NONE -> RW` 从无效项到有效项免 `sfence.vma`；`capture_trap_fp` 恢复 `sstatus.FS = Dirty`。
- **LA64**：`protect_region` 与缺页继续使用精准 8 KiB `invtlb 0x5`（含负表项清理）；`capture_trap_fp` 恢复 `CSR_EUEN = FPE` 并校验 `fcc`/`fcsr`；经实测回退了 `switch_roots_asid` 中给 `lat_ctx` 带来约 -5% 分支开销的 `ACTIVE_PGDH` 缓存。

---

## 3. 实测验证证据

### 3.1 本地门禁与对齐核对
- `cargo +nightly-2025-05-20 fmt --all --check`、`make check`：**361/361** 宿主单测通过（含新增单页 `protect_region` 与非对齐 COW 管道单测），双架构默认/`contest`/`contest,perf-profile` Clippy `-D warnings` 零告警，**36/36** Python 回归测试通过。
- `riscv64-linux-gnu-nm -S` 实测确认 `fast_copy_large` 位于 `0x802a8000`（大小 `0x3b0` B，完整位于单 4 KiB 页内）、`riscv64_trap_entry` 位于 `0x80250000`（4 KiB 对齐）。

### 3.2 远端安全探针（串行）
- `pthread-check`（`run.Y7LOa7K2`）：PASS（`pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi` 峰值 `< 1.4 MiB`/`msync`/`fd`/`nofile` rv+la/`pipe` rv+la）。
- `la-fcc-check`（`run.0ry5WsHO`）：PASS（`la-fcc-probe`、`la-fp-probe`、`la-user-probe` release+debug、`la-nested-trap`、`la-user-elf` 正反例与精确堆平衡）。
- `fp-probe`（`task-3288`）：PASS。
- `ramfs-frame-check`（`run.CFP1Auiw`）：PASS（363/363 单测、`ramfs-probe`、`msync-probe`、`shared-probe`、`persistent-probe`）。

### 3.3 双架构 2 轮 ABBA `lmbench`（基线 `snapshot:run.ONYwilzU`）
命令：`bash scripts/remote.sh perf-ab run.FXpNzNAV snapshot:run.ONYwilzU lmbench {rv|la} 2`

- **RV64（`run.3qegVgiS`）**：**25/25 指标双列完整**，总几何均值 **`1.344x (+34.4%)`**（`glibc-rv 1.370x (+37.0%)`、`musl-rv 1.319x (+31.9%)`）：
  - `prot_fault`：`musl-rv 7.35 → 1.94 µs (+279.6%)`、`glibc-rv 7.54 → 2.23 µs (+238.4%)`
  - `sig_overhead`：`musl-rv 19.33 → 7.61 µs (+154.1%)`、`glibc-rv 19.15 → 7.94 µs (+141.1%)`
  - `simple_read` / `simple_write` / `simple_syscall`：`+152%..+165%` / `+147%..+159%` / `+120%..+121%`
  - `pipe_bw`：`453–455 → 500–510 MB/s (+9.7%..+12.4%)`；`simple_open_close`：`+3.8%..+7.1%`；`musl-rv pagefault`：`+10.7%`
  - 无标签项：`lat_fs` create `+54%..+77%` / delete `+28%..+31%`，`lat_mmap 512k +8.7%`，`bw_file_rd io_only +5.1%`、`open2close +7.3%`，`bw_mmap_rd open2close +6.1%`
- **LA64（`run.aIzaifIo`）**：**候选 25/25 双列完整**（修复了基线 `glibc-la pagefault` 负值 `[-0.1546, -0.1334]` → 候选正值 `[+0.6247, +0.6455]`），总几何均值 **`1.550x (+55.0%)`**（`glibc-la 1.620x (+62.0%)`、`musl-la 1.482x (+48.2%)`）：
  - `prot_fault`：`musl-la 5.46 → 1.10 µs (+395.5%)`、`glibc-la 5.34 → 1.12 µs (+376.6%)`
  - `fork_exit` / `fork_execve`：`glibc-la 4945 → 1247 µs (+296.6%)` / `5382 → 1534 µs (+250.8%)`；`musl-la 1608 → 689 µs (+133.3%)` / `1935 → 893 µs (+116.7%)`
  - `simple_syscall`：`+201%..+207%`；`sig_overhead`：`13.65 → 4.62–4.85 µs (+181%..+196%)`
  - `simple_read` / `simple_write`：`+145%..+146%` / `+127%..+131%`；`musl-la file_write_bw`：`115 → 151 MB/s (+31.1%)`；`fork_sh`：`+17.7%..+19.0%`；`pipe_bw`：`657–658 → 706–714 MB/s (+7.3%..+8.7%)`
  - 无标签项：`lat_mmap 512k` `326–334 → 135–139 µs (+140%..+143%)`，`bw_mmap_rd open2close` `935–955 → 1567–1607 MB/s (+68%)`，`lat_fs` create `+44%..+63%` / delete `+28%`

### 3.4 跨套件护栏 ABBA（`libcbench,cyclictest,iozone,iperf,netperf`，2 轮 vs `snapshot:run.ONYwilzU`）
- **RV64（`run.QYAj4j25`）**：加权指数 **`102.21 (+2.21%)`**——`iozone 0.989x (-1.1%)`、`libcbench 1.004x (+0.4%)`、`iperf 0.969x (-3.1%)`、`netperf 0.986x (-1.4%)`、`cyclictest 1.643x (+64.3%)`（第 2 轮 `musl-rv stress_p8` 在 400 任务压力下出现 7/8 活跃线程波动，第 1 轮 8/8）。
- **LA64（`run.61C2DGNE`）**：加权指数 **`104.07 (+4.07%)`**——`iozone 1.038x (+3.8%)`（`musl-la t4_rereaders +27.6%`、`t4_rewriters +24.5%`）、`libcbench 1.123x (+12.3%)`（`glibc-la +18.6%`、`pthread_createjoin +87.3%`）、`iperf 0.985x (-1.5%)`、`netperf 1.016x (+1.6%)`、`cyclictest 0.547x`（单次 3.5 ms 宿主机抖动毛刺拉高 `no_stress_p8_max`，而 `no_stress_p1_avg +50.0%`、`stress_p1_avg +19.4%`）。

### 3.5 最终树全量 24 组双架构功能回归（`run.Bxke2qmf`）
命令：`bash scripts/remote.sh default-entry-check run.FXpNzNAV`
- 证据目录：`logs/remote/run.Bxke2qmf/logs/default-entry.2WvDtGfH`（`Status: 0`、`Task status: 0`、`Evidence fetch status: 0`）
- 产物 SHA-256：`kernel-rv` `f650f66482cb...`、`kernel-la` `d659cfadd3fd...`
- **RV64（`1723 s`，QEMU 退出 `0`）**：`DEFAULT ENTRY PASS (riscv64)` **24/24**，`ltp-musl = 4993/0`（skip 105）、`ltp-glibc = 5055/0`（skip 107）、`libctest-musl = 217/217`、`libctest-glibc = 177/217`，堆与页帧 `balanced=true`，只读盘 SHA-256 `95973543db6b...` 不变。
- **LA64（`1628 s`，QEMU 退出 `0`）**：`DEFAULT ENTRY PASS (loongarch64)` **24/24**，`ltp-musl = 5018/0`（skip 92）、`ltp-glibc = 5105/0`（skip 80）、`libctest-musl = 217/217`、`libctest-glibc = 179/217`，堆与页帧 `balanced=true`，只读盘 SHA-256 `1aa79d03cf41...` 不变。
- 四列 LTP 合计 **`20,171 passed / 0 failed / 0 broken / 0 warnings`**，0 PANIC，0 新增未支持系统调用。
- 最终树 `run.Bxke2qmf` 中的 `lmbench` 关键实测保持并进一步抬升：`prot_fault` LA64 `0.76 / 0.81 µs`、RV64 `1.97 / 1.88 µs`；`sig_overhead` LA64 `5.04 / 5.62 µs`、RV64 `8.02 / 8.35 µs`；`file_write_bw` `musl-rv 185 MB/s` / `glibc-rv 722 MB/s` / `musl-la 213 MB/s` / `glibc-la 1116 MB/s`；`glibc-la Pagefaults = 0.9098 µs`（正值完整）。

---

## 4. 失败、否定结论与修正过程留档

1. **Wave 1 `nofile-probe` 失败（`run.Uf8uX1eu`）**：`openat(O_CREAT)` 快路径先 `filesystem.create()` 再检查 `nofile` 导致 `EMFILE` 残留新建 inode；将容量与路径预留前置后 `run.kzPwLIDK` / `run.Y7LOa7K2` 全绿。
2. **Wave 1 RV64 `bw_file_rd -22.7%` / `pipe_bw -12.8%` 回退（`run.ylv5kmxs`）**：`objdump` 实证 `fast_copy_large` 256 B 主循环跨越 `0x802a3000` 4 KiB 代码页边界被 QEMU TCG 拆 TB；在 `phys.rs` 加 `.balign 512`/`.balign 256` 后彻底消除并转正为 `+5%..+12%`。
3. **Wave 1 `sig_overhead` 未提速、`prot_fault -10%..-17%`**：`lmbench` `benchmp` 使用 `double` 激活 FP，致 Wave 1 的 `user_fp_is_clean_zero()` 100% 未命中；Wave 2 改为 `TrapFpSnapshot` 全量活跃 FP 支持。
4. **Wave 2 首轮 `lat_sig catch` 缺失与 `prot_fault -21%`（`run.YzsDSGCg`）**：`capture_trap_fp` 复用 `*_save_user_fp` 后未恢复 `sstatus.FS` / `CSR_EUEN`，在陷内 `RESUME` 下关闭了用户态 FPU 并在下次 FP 指令时触发旧 `USER_FP_SOURCE` 覆写；同时内联 `TrapFpSnapshot` 膨胀 `handle_user_trap` 栈帧拖累 `stat`/`fstat`。修复 CSR 恢复并拆出 `#[inline(never)]` 助手后彻底根治。
5. **Wave 2 二轮 `sig_overhead = 0.02 µs` / `musl-rv` 缺失（`run.4lMxEoyL`）**：`lat_sig catch` 用 `T(kill(me, SIGUSR1)) - T(kill(me, 0))` 计算，仅加速 `sig in 1..=64` 而未加速 `kill(me, 0)` 造成基准失配；补齐 `kill(self, 0)` 存在性快路径与单页 `mprotect(226)` 陷内直通后，`run.3qegVgiS` / `run.aIzaifIo` 四列均呈现诚实正值与 2.4–5.0× 加速。
6. **`la-fcc-check` 暴露两处历史遗留（`run.gvxCrx0x` / `run.dFG922ig`）**：`user.rs` 在 `diagnostics=true` 漏打 `UserEvent::PageFault` 诊断行；`TaskTable::new()` 预分配 14,336 B 槽位在进程族退出后未归还堆导致 `check-la-elf.py` 报错。修复后 `run.0ry5WsHO` 全绿。
7. **LA64 `ACTIVE_PGDH` 负向结论**：Wave 2 `run.aIzaifIo` 中 `switch_roots_asid` 的 `ACTIVE_PGDH` 分支判断使 LA64 `lat_ctx 16p..96p` 退化约 `-5%`，已直接回退保持无分支切换。
8. **全量回归首轮 16 项 LTP `nobody`/`S_ISGID` 回归（`run.wZvURCxc`）**：`files.set_cred` 仅在慢路径 `UserEvent::File` 同步，未在进入用户切片前同步，导致 `seteuid(65534)` 后进入 `dispatch_fast` 误按 root 执行 `openat`/`unlinkat`，且 `openat(O_CREAT)` 遗漏 `stamp_owner`。在 `process.rs` 切片前同步 `FsCred` 并在 `file.rs` 补齐 `fsuid == 0` / `is_path_readonly` / `stamp_owner` 后，`run.Bxke2qmf` 双架构 24/24 全绿（LTP 20,171/0/0）。

---

## 5. 已知限制与后续工作

- `lat_ctx`（RV64 `~39 µs`、LA64 `23–40 µs`）与 `pipe_lat` 受限于 QEMU 10.0.2 TCG 单核跨进程页表切换软 TLB 重填开销；
- `cyclictest` 在 400 任务 `hackbench` 压力下受宿主机瞬时调度抖动影响仍存在偶发 `max` 毛刺或 `musl-rv stress_p8` 7/8 线程波动；
- Phase 19–26 全部改动目前仍在未提交工作树中，待用户审阅并明确授权后再拆分提交、推送至官网实测以获取真实平台分数并校准下一轮优先级。
