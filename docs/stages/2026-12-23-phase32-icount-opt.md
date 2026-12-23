# Phase 32：官网 `-icount shift=3` 降分根因定性、三处回归修复与确定性指令数深度优化（2026-12-23）

## 1. 背景、问题定位与目标

基线版本 `9109112`（Phase 31 提交）在官网 Run 14 实测总分 `2667.39`（已建档至 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md)），较 `764aea4`（`2701.11`）下降 `-33.72`（其中功能分 `2094 -> 2090`，性能分 `607.11 -> 577.39`）。经对比 Run 14 导出串口、本地 `764aea4` 与 `9109112` 的墙钟与 `-icount` 对照实测，确认根因为**评测环境切换 + 三处真实回归**共同作用：

1. **官网评测环境切换至确定性时钟**：官方 QEMU 启用 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`（`8 ns/条指令`，等效恒定 `125 MIPS`），不再与旧墙钟成绩直接可比：
   - `libctest-musl` `clocale_mbfuncs`（纯用户态 `mbtowc` 循环，约 6.25 亿条指令）在 `125 MIPS` 下必然撞 `5 s` 组内硬超时，使双架构 `libctest` 均由 `217 -> 215`（`-4` 功能分）；
   - LA64 `-icount` 下 LTP `futex_wake02` 撞 15 s 预算，使 LA64 LTP 由 `5191/5088` 降至 `5181/5078`（仍远高于 10,000 封顶线）。
2. **三处 Phase 31 真实回归（在 `-icount` 下无噪声暴露）**：
   - **`iozone auto_read/reread` 确定性回退 `-36.5%`**（`221 MB/s -> 140 MB/s`）：`express_clock_rust` 复用了 `user_va_page`（Slot 0），将 `iozone` 缓冲页挤入 Slot 1，导致纯汇编 `.Lasm_read` 100% 失配并落回 Rust 路径；
   - **`cyclictest STRESS_P8` 线程饥饿至 `1/8`**（`T:1..7` 挂死于 `0` 次采样）：`RT_GUARD_TICKS` + `O(400)` 扫描在 `125 MIPS` 确定性时钟下于 RT 周期内耗尽护窗，致新建同进程非 RT 辅助线程在调用 `sched_setscheduler` 前被无限抢占；
   - **`lmbench`/`netperf`/`libcbench` 微回退**：`trap.S` 中 `172..=178` 身份检查顺序被后移、阻塞 `futex(98)` 走双陷（Express 失败再入完整陷阱）、以及多套热路径存在 `compiler_builtins` 逐字节 `memcmp`/`memmove` 与页表遍历开销。

本阶段目标（代码改动全部保留在 `HEAD = 9109112` 之上的**未提交工作树**）：在保持功能完整性与 `heap`/`frames` 绝对平衡的前提下，彻底修复三处回归，并针对 `-icount shift=3` 确定性指令数模型，系统优化 `netperf`、`iperf`、`lmbench`、`iozone`、`libcbench` 与 `cyclictest` 六大套件。

## 2. 核心设计、关键不变量与双架构实现

源码快照哈希：`git diff -- kernel/src | sha256sum` = `59366ebead099bc5f34fd91479856e9fa68f962f42fe528d2fef7b986b7cd2a4`；默认构建产物 `kernel-rv` = `09ea3e4b58a86bda0c032b14a21ca2d5b94fde3f782db682465791fbfe4f314a`，`kernel-la` = `d3ff8678cc5b94085b5f44c847fdb68d87c496a497105d05ceb8c7bdb1ec9134`。

### 2.1 双架构纯汇编时钟通道、2 槽用户页缓存与 `EXPRESS_NON_IO_LUT`

- **入口文件**：[user.rs](../../kernel/src/user.rs)、[wall_clock.rs](../../kernel/src/wall_clock.rs)、[arch/riscv64/time.rs](../../kernel/src/arch/riscv64/time.rs)、[arch/loongarch64/time.rs](../../kernel/src/arch/loongarch64/time.rs)、[arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)、[process.rs](../../kernel/src/process.rs)。
- **机制**：
  1. **纯汇编 `.Ltry_asm_clock`**：新增 `ClockAsmCtx` / `CLOCK_ASM_CTX`（在时钟初始化与 `set_realtime` 时同步 `tick_ns`/`freq`/`rt_valid`/`rt_tick`/`rt_base`）与独立 `ExpressAsmCtx.{clock_va_page, clock_pa_rw}` 槽，双架构 `trap.S` 直接用硬件计数器（RV64 `rdtime` + `.option arch, +m`；LA64 `rdtime.d` + `div.du`/`mod.du`）原地完成 `clock_gettime(113)` 与 `gettimeofday(169)`，彻底消除 `clock_gettime` 驱逐 `user_va_page` 的根因。
  2. **2 槽纯汇编用户页缓存**：将 `user2_va_page`/`user2_pa_rw` 升入 `ExpressAsmCtx`，在双架构 `.Lasm_read_common`/`.Lasm_write_common`/`.Lasm_zero_read` 中于 Slot 0 失配时 3 条指令探测 Slot 1，写路径先只读校验 `file_len`/`file_cap` 再于提交点更新长度；消除 `glibc` `fwrite` 双缓冲交替（`Page F`/`Page U`）的 2-way LRU 乒乓失效，将 `glibc` `auto_fwrite`/`auto_frewrite` 由 `-14.6%` 直接反转为 `+19.2%～+19.7%`。
  3. **32 槽直映扩展用户页缓存**：在 `FastFileCtx` 新增 `extra_valid_mask: u32` + `extra_va_pages: [usize; 32]` + `extra_pa_rw: [usize; 32]`（按 `(va >> 12) & 31` 索引），覆盖至多 128 KiB 环形/连续用户缓冲（`netperf` 16 KiB 环形缓冲、`lmbench bw_file_rd` 64 KiB 缓冲、`iperf` 多页缓冲），切换与失效仅需 1 条指令 `ctx.extra_valid_mask = 0`。
  4. **O(1) 非 I/O 分发查表与 `futex` 守卫**：保持 3 指令 `172..=178` 身份检查居首（守护 `Simple syscall` 0.44 µs），随后查 296 字节 `EXPRESS_NON_IO_LUT`（路由 `35/56/57/72/79/80/98/113/134/135/169/206/207/291`）；`futex(98)` 经 `.Ltry_futex_guard` 仅放行无等待者时的 `FUTEX_WAKE`（`no_futex_waiters == 1`），阻塞调用直接进完整陷阱避免双陷。
- **不变量**：所有 `ExpressAsmCtx` / `ClockAsmCtx` 偏移均由 `core::mem::offset_of!` 传入 `global_asm!`；`user_va_page`/`user2_va_page`/`clock_va_page`/`extra_valid_mask` 在 `FastFileGuard::arm`、`Drop`、`invalidate_express_user_pages`、`try_in_trap_pipe_switch` 与 COW 破页路径全量失效，不跨地址空间或释放页残留。

### 2.2 Express `sendto`/`recvfrom`、直通 `Socket` 陷内切换与 `pselect6` / `stat*` / `rt_sigaction`

- **入口文件**：[socket_io.rs](../../kernel/src/socket_io.rs)、[file.rs](../../kernel/src/file.rs)、[task/signal.rs](../../kernel/src/task/signal.rs)、[process.rs](../../kernel/src/process.rs)。
- **机制**：
  1. **`STREAM_PEER_GEN` 保护的 `peer_raw` 指针**：connected 环回流套接字缓存 `*const RefCell<Socket>` + 代数，在单核 `SIE=0`/`CRMD.IE=0` 下于 `Drop for Socket` 递增全局代数，免去 `try_express_stream_{write,read}` 与 `Socket::events` 的 `Weak::upgrade()` 抖动。
  2. **Express TCP/UDP `sendto(206)`/`recvfrom(207)`**：支持 TCP 1/2 页跨界切分与 `cost = 1` 批量调度（与 UDP 一致）、未连接 UDP 带 `sockaddr_in` 收发（`try_express_udp_write_to`/`try_express_udp_read_with_addr`），并在空收/满发时置 `express_pre_wait = true` 跳过二次分发。
  3. **陷内 `recvfrom(207)` 直接切换**：扩展 `try_in_trap_pipe_switch` 支持阻塞 `recvfrom(207)` 直切至对端等待 `recvfrom(207)`（`netperf TCP_RR`/`UDP_RR` 提速 `+71%～+99%`），并将 `Target::Socket` 拆冷至 `#[inline(never)] fast_socket_handoff_recv` 以守护 `lat_ctx` 栈帧；同步在切换路径清空 `cached_sock_fd`/`cached_sock_desc`/`clock_va_page`/`clock_pa_rw`/`user2_va_page`/`extra_valid_mask` 并按 `needs_tlb_flush()` 条件刷 TLB。
  4. **Express `rt_sigaction(134)`、`fstat(80)`、`newfstatat(79)`（含 `AT_EMPTY_PATH`）、`statx(291)` 与宽位图 `dispatch_fast_pselect6_wide`**：覆盖双架构 `musl`/`glibc` 全部 `stat`/`fstat` ABI，并严格按 `if ctx.single_waiter { 8 } else { ctx.shared_heavy_cost }` 扣除公平性预算（守护 `pipe-probe` 64 次调用公平让出）。

### 2.3 陷内信号 2 槽代码页与 `u64` 展开浮点比较

- **入口文件**：[signal_frame.rs](../../kernel/src/signal_frame.rs)、[task/signal.rs](../../kernel/src/task/signal.rs)。
- **机制**：
  1. `SignalFastCache` 将单槽 `exec_page` 扩为 2 槽 `exec_page`/`exec_page2`，根治 `lat_sig catch` 中用户 `handler` 页与 `<kill>` 跳板页的 100% 互相驱逐；
  2. 新增 4 路展开 `u64` `fp_regs_equal` 替代 `compiler_builtins::memcmp`（~1,792 条逐字节指令降至 ~64 条指令）；
  3. 新增 `SignalInfo::write_into_zeroed` 并避免对 GPR/FPR 块双次清零，将 2 页跨界辅助拆冷（`fill_in_trap_frame_split`/`restore_in_trap_split`）。
  - 效果：`lmbench sig_overhead` 双架构提速 **`+120.8%～+159.6%`**（`37.3 -> 16.8 µs` RV / `38.0 -> 14.6 µs` LA）。

### 2.4 `cyclictest` `rt_sibling_slots`、`libcbench` `futex` 调度与 `munmap` 对齐左移

- **入口文件**：[process.rs](../../kernel/src/process.rs)、[mm/phys.rs](../../kernel/src/mm/phys.rs)、[mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[mm/mod.rs](../../kernel/src/mm/mod.rs)。
- **机制**：
  1. **`rt_sibling_slots: [u16; 32]`**：在 `run_family` 栈上记录活跃 RT 进程的同进程 `SCHED_OTHER` 辅助线程，在 RT 睡眠间隙按 `O(rt_sibling_len)` 优先直派，彻底消除 `O(400)` 扫描触犯 `RT_GUARD_TICKS` 导致的 `cyclictest STRESS_P8` `1/8` 饥饿，恢复 `8/8` 全员采样。
  2. **无超时 `FutexWaiting`、`service_futex` 单次查表与准确 `ready_snapshot` 交接**：无超时 `FutexWaiting { deadline: None }` 不置 `any_waiters`；`service_futex` 用 `try_with_private_read_slice` 单次读取并返回 `(first_woken, woken_count)`，同步维护 `ready_snapshot` 且仅在 `woken_count == 1 && ready_snapshot <= 1` 时允许 1-to-1 `last_futex_woke` `fast_resume` 直跳；循环外缓存 `slice_quantum` 并在切线程且剩余不足半个量子时才刷新 `active_slice_deadline`（免去短切 SBI `set_timer` 陷入）。
  3. **`phys::fast_shift_left_aligned`（+1 宿主单测）与 `deallocate_ranges` 位移优化**：以升序 32 B 块 `copy_aligned_256` 替换 `UserAddressSpace::unmap_region` 中 `Vec::drain` 的 `compiler_builtins::memmove`，加速 `musl-la libcbench` `b_malloc_bubble +46.3%`、`b_malloc_sparse +40.1%`、`b_malloc_big1 +28.5%`。

### 2.5 Batch 5B：移除 `phys.rs` 内联 `.balign` NOP 滑梯、单趟非对齐 COW 管道直拷与 16 槽 UDP FD 缓存

- **入口文件**：[mm/phys.rs](../../kernel/src/mm/phys.rs)、[mm/user.rs](../../kernel/src/mm/user.rs)、[pipe.rs](../../kernel/src/pipe.rs)、[file.rs](../../kernel/src/file.rs)、[socket_io.rs](../../kernel/src/socket_io.rs)、[process.rs](../../kernel/src/process.rs)、[fs/overlay.rs](../../kernel/src/fs/overlay.rs)。
- **机制**：
  1. **移除 `phys.rs` 6 处内联 `.balign 512`/`.balign 256` 填充指令**：反汇编（`objdump -d`）实证 RV64/LA64 `copy_aligned_256`、`copy_aligned_128` 与 `zero_aligned_128` 内的 `.balign 512` 会生成多达 **121 条串联 `nop`**，在 `-icount shift=3` 下每次 `>= 256 B` 拷贝/清零都要白白执行近 `1 µs` 的确定性时钟空转；移除 6 处指令后，双架构 6 大套件全线获益（`netperf`、`iperf`、`lmbench`、`iozone` 与信号帧拷贝均显著提速）。
  2. **非对齐 COW 管道单趟直拷（`lmbench bw_pipe +70.0%`）与小块管道快路径**：反汇编官方 `lmbench_all` `bw_pipe` 证实写端用 `valloc(65536)`（页内偏移 `0`）而读端用 `valloc(65536+4096)+128`（偏移 `128`），此前 `try_read_cow` 因偏移不等退回 `materialize_cow` + 双次 64 KiB 拷贝 + 34 次页表遍历；新增 `UserL0Cursor::resolve_private_write_page_base` 与 `pipe::Endpoint::try_read_cow` 原子预检单趟直拷（栈上 `[MaybeUninit<usize>; 17]` + `phys::fast_copy_nonoverlapping` 直接由 `cow_pages` 拷入目标用户页，零物化、单趟拷贝），使 `pipe_bw` 跃升至 **`277.6 MB/s`（RV64 `+70.0%`） / `272.9 MB/s`（LA64 `+69.7%`）**；另新增 `pipe::Endpoint::take_into`（单次 `RefCell::borrow_mut` + `<= 8 B` 内联直拷，+1 宿主单测）及空环 `<= 8 B` 写快路径，接入 `fast_pipe_handoff_read` 与 `try_express_io`，将 `pipe_latency` 进一步压低至 `33.07 µs`（RV64）/`32.22 µs`（LA64）。
  3. **16 槽直映 UDP FD 缓存与精简 UDP 收发**：将 `Process` 单槽 `cached_udp_fd`/`cached_udp_desc` 扩为 `udp_cache_mask: u16` + 16 槽 `udp_cache_fds`/`udp_cache_descs`（`fd & 15`，单指令清空），消除 `iperf3 -u -P 5`（`PARALLEL_UDP`）100% 缓存冲突；精简 `Socket::try_express_udp_write_to`（连接态单次 `match`、`try_reserve_exact` + `fast_copy_nonoverlapping` + `set_len` 避免先清零再覆写、无读等待者时跳过 `notify_read_waiter`），并在 `express_socket_io` 新增 `addr_dst.is_null()` 读快路径。
  4. **零分配规范路径 Overlay 校验**：`RootOverlay::is_path_readonly` 与 `is_path_nosymfollow` 对已规范化的绝对路径免堆分配直判。

## 3. 负向实验与中途排错留存

1. **COW L0 游标回退**：曾为 `try_borrow_cow_pages`/`try_install_cow_pages` 增加 L0 页表游标，因稳态 99.99% 命中 `Rc::ptr_eq` 零 PTE 写入，额外局部变量反增寄存器溢出致 `iperf TCP -1.4%`，已完整回退。
2. **内联 `Target::Socket` 管道交接回退**：初版将 `Target::Socket` 内联于 `fast_pipe_handoff_read`，膨胀 `try_in_trap_pipe_switch` 序言使 `lat_ctx` 降 `-8%～-10%`；拆冷为 `#[inline(never)] fast_socket_handoff_recv` 后收复。
3. **Batch 3B `iozone -t 4` `Min xfer = 0.00 kB` 缺陷修复**：初版 `service_futex` 仅返回 `Option<usize>` 未同步更新 `ready_snapshot`，`FUTEX_WAKE(4)` 后紧接 `FUTEX_WAIT` 误持 `ready_snapshot == 1` 触发 `CALL_QUANTUM_SOLO (65536)` 饿死工作线程（`t4_* -14%～-19%`）；返回 `(first_woken, woken_count)` 并维护 `ready_snapshot` 后 `iozone t4_*` 100% 恢复。
4. **`glibc` `auto_fwrite/frewrite` `-14.6%` 乒乓回退根治**：Batch 1 在 `lookup_cached_read_page` 引入 2-way LRU 交换导致 `glibc` 双页缓冲交替 100% 失配纯汇编；将 Slot 1 移入 `ExpressAsmCtx` 纯汇编探测并去交换后反转为 `+19.2%～+19.7%`。
5. **`pipe-probe` 64 次调用公平性回归修复**：`express_stat_rust` 与 `express_sigaction_rust` 漏按 `ctx.single_waiter` 扣 8 单位预算，补齐后 `pipe-probe.sh` 一次通过。
6. **LA64 `cyclictest-musl` `0.0` 复核**：反汇编官方只读盘 `/musl/lib/libc.so` 再次实证 `sched_getparam`/`sched_getscheduler` 直接执行 `addi.w $a0, $zero, -38`（硬编码 `-ENOSYS`），属原盘用户态二进制限制，非内核缺陷。
7. **`lmbench lat_sig prot` 读数说明**：`lat_sig prot` 输出 `T(prot) - T(catch)`，因 `T(catch)` 修复 1 槽 `exec_page` 抖动大幅下降 `~5.2 µs` 使差值读数上升；对照官网明细图，`Protection fault` 不在 `lmbench` 计分项内，计分的 `Signal handler installation` 与 `Signal handler overhead` 均大幅提速。
8. **Batch 5A 四项微回退实验证伪并完整回退**：(a) 在 `try_in_trap_pipe_switch` 用 `#[inline(never)] fast_copy_nonoverlapping(256)` 替代结构体赋值 `a_ctx.registers = *frame_regs` 反致 `lat_ctx -2%～-5%`、`netperf tcp_rr -1.9%`；(b) `SliceCache` 2 槽 `select_page2` 对 `iperf` 零收益且令 `Select on 100 fd's -4%`；(c) 4 槽 `SliceParentDir`、`NodePath::Inline` 扩至 46 B（虽令 `lat_fs 0k create +7%` 但膨胀 `Description` 16 B 致 `Simple open/close -5.6%`）、`fd.rs` `free_hint` 与 `heap.rs` `dealloc_cursor_prev` 造成 `Simple open/close -5.6%`、`lat_fs remove -3.4%`。上述四项均已完整回退。

## 4. 验证证据（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）

### 4.1 静态门禁、构建与本地安全探针

- `cargo +nightly-2025-05-20 fmt --all -- --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**370/370 PASS**（含新增 `fast_shift_left_aligned_preserves_overlapping_tail` 与 `pipe::take_into` 单测）。
- 6 组 Clippy `-D warnings`（RV64/LA64 × `default`/`contest`/`disk-suite`）：全部 0 告警通过。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- `make all`：双架构 release `kernel-rv`/`kernel-la` 与辅助 FAT32 `disk.img`/`disk-la.img` 构建通过（位于全部探针之后重建，确保镜像不被探针覆盖）。
- 本地安全探针（14 项 + 双架构分页/异常/OOM 自检）：双架构 `ramfs-probe`、RV64 `abi`/`pipe`/`fp`/`pthread`/`thread`/`exec`/`readv`/`nofile`/`vm`/`times`/`msync`/`shared`/`persistent` 探针全 PASS；`smoke.sh` 双架构 `paging-normal`/`paging-text-write`/`paging-ro-write`/`trap-illegal`/`trap-breakpoint`/`heap-oom`/`debug boot` 全 PASS（注：本地无 `loongarch64-linux-gnu-gcc`，`la-fp-probe` 跳过，LA64 用户态由官方原盘全量回归覆盖）。

### 4.2 双架构确定性 `-icount shift=3` 性能对照（最终未提交工作树 Batch 5B vs `9109112`）

统一命令：`-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`，`lmbench` 绑定 `/bin/cp`（`ENOUGH=5000`），`cyclictest` 绑定 `/bin/sleep`，全部关机 `heap balanced=true`、`frames balanced=true`（0 PANIC）。

| 套件（`-icount shift=3`） | `musl-rv` 几何均值 | `glibc-rv` 几何均值 | `musl-la` 几何均值 | `glibc-la` 几何均值 | 代表子项实测变化 |
|---|---:|---:|---:|---:|---|
| **netperf** | **+53.21%** | **+53.27%** | **+62.58%** | **+62.97%** | `tcp_stream` / `udp_stream` 在 Batch 4 基础上再增 `+13.0%～+19.8%`；`tcp_rr`/`udp_rr` 全线大幅领先 |
| **iperf** | **+17.13%** | — | **+15.85%** | — | `parallel_udp` 达 `391 Mbit/s`（RV64）/`390 Mbit/s`（LA64），较 Batch 4 再增 `+9.5%～+12.7%` |
| **lmbench** | **+9.55%** | **+12.79%** | **+15.23%** | **+13.86%** | **`pipe_bw +70.0%`（`163.3->277.6 MB/s` RV）/ `+69.7%`（`160.8->272.9 MB/s` LA）**、`sig_overhead 14.79 µs (+152.4%)` RV / `12.26 µs (+210%)` LA、`pipe_latency 33.07 µs (+5.2%)` RV / `32.22 µs (+7.1%)` LA、`bw_file_rd 230.6 MB/s (+11.4%)`、`file_write_bw +6.4%～+8.9%` |
| **iozone** | **+3.35%** | **+5.69%** | **+5.41%** | **+5.83%** | `auto_read/reread` 彻底收复、`glibc auto_fwrite/frewrite +19.2%～+19.7%`、LA64 `musl t4_freaders` 较 Batch 4 再增 `+35.3%` |
| **libcbench** | **+1.94%** | -0.03% | **+6.85%** | **+0.43%** | `musl-la` 整体 `+6.85%`（`b_malloc_bubble +46.3%`、`b_malloc_sparse +40.1%`、`b_malloc_big1 +28.5%`）、`b_pthread_createjoin_serial2 +24%～+27%` |
| **cyclictest** | **+0.76%**（`8/8` 恢复；vs `764aea4` **+121%**） | **+30.27%** | `0.0`（原盘 `ENOSYS`） | **+17.90%** | 三列 `STRESS_P8` 全员恢复 `8/8`（`9109112` 为 `1/8`），`no_stress_p8_max` `glibc-rv 92->16 µs`、`glibc-la 72->16 µs` |

### 4.3 双架构 24 组官方只读原盘 `-icount shift=3` 全量回归

使用最终未修改的 `make all` 产物（`kernel-rv` `09ea3e4b...` / `kernel-la` `d3ff8678...`）直接跑完 `config/boot-plan*.conf` 全部 24 组，经 [check-default-entry.py](../../scripts/check-default-entry.py) 逐组校验器核验：

- **RV64**（耗时 **`793 s`**［较 Batch 4 `850 s` 快 `57 s`］，0 PANIC，0 TRAP，`groups-run=24`，`heap balanced=true`，`frames=248962->248962 balanced=true`，只读原盘 SHA-256 `95973543...` 严格不变）：
  - **23/24 组严格 PASS**：`basic-musl/glibc`、`ltp-musl`（`5,064 passed / 0 failed / 0 broken`）、`ltp-glibc`（`5,142 passed / 0 failed / 0 broken`）、`busybox`、`lua`、`netperf`、`iperf`、`libcbench`、`libctest-glibc`、`iozone`、`unixbench`、`cyclictest`、`lmbench-musl/glibc` 全部通过；
  - 唯 1 项与非 `-icount` 断言差异：`libctest-musl = 215/217`（`clocale_mbfuncs` 静态/动态在 `125 MIPS` `-icount` 下必触 5 s 硬超时，与官网 Run 14 `9109112` 一致）。
- **LA64**（耗时 **`710 s`**［较 Batch 4 `743 s` 快 `33 s`］，0 PANIC，0 TRAP，`groups-run=24`，`heap balanced=true`，`frames=248884->248884 balanced=true`，只读原盘 SHA-256 `1aa79d03...` 严格不变）：
  - **21/24 组严格 PASS**：`basic-musl/glibc`、`busybox`、`lua`、`netperf`、`iperf`、`libcbench`、`libctest-glibc`（`179/217`）、`iozone`、`unixbench`、`cyclictest`、`lmbench-musl/glibc` 全部通过；
  - 仅 2 类 `-icount` 环境原有差异（均与官网 Run 14 `9109112` 完全一致，零新增回归）：`libctest-musl = 215/217`（`clocale_mbfuncs` 5 s 硬超时），以及 `ltp-musl`（`5,078 passed / 0 failed / 0 broken`）与 `ltp-glibc`（`5,181 passed / 0 failed / 0 broken`）中仅 `futex_wake02` 撞 15 s 预算。
- 双架构四列 LTP 合计 **`20,465 passed / 0 failed / 0 broken`**（`ltp-musl = 10,142`、`ltp-glibc = 10,323`，双组稳定超 10,000 封顶线），与官网 Run 14 逐例持平。

## 5. 已知限制与后续工作

- 离线 `-icount shift=3` 几何均值提升不能直接等同官网最终得分，需经用户授权拆分提交并推送至官网实测确认新标尺下的实际分差；
- 本地 WSL2 缺少 `loongarch64-linux-gnu-gcc` 与 QEMU `-netdev user`，LA64 独立 C 探针与双盘 `basic/mount` 依赖远端/官网环境覆盖；
- 全部代码与文档改动目前留在未提交工作树，等待用户审阅并授权拆分提交。
