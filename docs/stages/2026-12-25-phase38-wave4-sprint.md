# Phase 38 阶段记录（Wave 4A–4C：64 帧位图/VM 批处理、RAMFS 零页预提升与 2-iov `readv`、纯汇编空管道写/活跃 FP 信号/`clone3` 直切与 Socket Express 冲刺）

## 1. 背景与目标

- **基线版本**：`HEAD = origin/main = github/main = 5d4a4b0`（Phase 37 Waves 1A–3I 已冻结并推送，相对 `cd2c5d3` 官网 Run 19 实测 `2780.6743` 已取得确定性 `-icount shift=1` 4 项公式套件离线代理 `+12.528`，全 6 套件 Weighted Perf Index `135.69`）。
- **本阶段目标**：在不触碰任何时钟/计分规则、不修改只读官方测试盘、不抄袭任何外部代码、维持全部安全/FP/FCC/异常/分页探针与双架构 24 组官方原盘回归 100% 严格通过的前提下，面向 `lmbench`（`lat_ctx`、`pipe_latency`、`sig_overhead`、`lat_fs_*_create`）、`libcbench`（`b_pthread_createjoin_serial2`、`b_malloc_*`）、`iozone`（`musl freaders`）、`iperf`（TCP 吞吐）与 `netperf`（`tcp_crr`）执行 Wave 4A–4C 深挖冲刺，并逐波核验无跨套件回退。
- **被测代码快照**：**未提交工作树**（基于 `HEAD = 5d4a4b0`，18 个 `kernel/src` 文件修改，未暂存/未提交），`git diff -- kernel/src | sha256sum` = `b61fd17732154038d3ad49d6096e4894b5ae7e0294c8af57ba5f4c17c5d393e3`。
- **结论边界**：以下性能增幅与离线公式代理分均产自远端 128 核官方镜像容器 QEMU 10.0.2（`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）同条件 A/B，**不等同于比赛平台最终官网得分**；当前提交尚未送测官网。

## 2. 设计理由与关键实现入口

### 2.1 Wave 4A：64 帧整字位图分配/回收、VM 精简与 `madvise`/`mmap`/`munmap` 直通
- **全字位图批量分配与合并回收**（[kernel/src/mm/mod.rs](../../kernel/src/mm/mod.rs)，+1 宿主单测 `allocate_batch_and_deallocate_ranges_word_fast_paths_preserve_exact_bitmap`）：`FrameAllocator::allocate_batch` 新增 64 帧全零字快路径（整字置 `!0` 并步进 64）与按字扫描，`deallocate_ranges` 在连续范围合并后走整字清零，减少缺页、批量回收与 `fork_sh` 期间的位图循环指令数。
- **匿名区预取限幅与惰性/未初始化回收栈**（[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)）：`AnonVma` 预取上限收紧至 `16`/`4`、`UserHeap` 至 `32`/`8`；`unmap_region` 与 `madvise_range_ex` 对 `aux_vmas.is_none()` 短路，将 128 槽 `free_batch` 改为 `[MaybeUninit<FrameRange>; 128]`（消除每次 `munmap`/`madvise` 栈数组零初始化），并在 `unmap_region` 合并跨块 `all_mapped` `clear_run`。
- **Express 直通 `munmap(215)`、`mmap(222, 0x22)` 与 `madvise(233)`**（[kernel/src/process.rs](../../kernel/src/process.rs)）：在 `ctx.rt_deadline == 0 && !space.uses_shadow_tables()` 下直接调用 `unmap_region` / `map_anonymous_private_free` / `madvise_range` 并以精确区间 `invalidate_express_user_pages_range` 替代全页缓存清空。

### 2.2 Wave 4B-1：RAMFS `InlineName` 整字比较、独占帧缓存复用与零页预提升纯汇编写入
- **8 字节对齐 `InlineName` 与 `NodePath::Joined`**（[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)）：`InlineName { words: [u64; 2] }` 以双 `u64` 比较/构造替换逐字节路径比较；`match_user_prefix_abs` 在页内采用安全 64 位移位合并比较；`try_express_close_cached_leaf` 同步覆盖 `NodePath::Shared(parent)`，保障 `Simple open/close` 单跳命中。
- **独占 `Inline` 帧回收池与自适应零页预提升**（[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)、[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)，+1 宿主单测 `express_open_hit_packed_zero_cap_and_demote_preserve_exact_quota_and_data`）：`recycle_unlinked_file_slow` 暂存独占未共享帧供后续创建复用；当自适应 `ctx.create_write_hint` 为真时，`express_open_create_file_hit_packed` 预提升零页槽并下发 `file_zero_cap`/`file_zero_mask` 至 `EXPRESS_ASM_CTX`，由双架构 `.Lasm_write_cap_miss` 与 `Zicboz`/`LASX` `.Lasm_write_zero_cross` 直接在纯汇编内完成新建文件首写（若关闭前未写入，则经 `demote_unused_zero_inline` 精确归还帧配额并清零 `create_write_hint`）；同时精简 `prearm_express_ram_fd` 冗余活跃 FD 缓存检查，仅保留 `non_ram_fd_mask` 位清理。

### 2.3 Wave 4B-2/4B-3：纯汇编 1..=8 B 空管道写、`PIPE_WRITE_CACHE`、活跃 FP 信号帧与子优先 `clone`/`clone3` 直切
- **纯汇编 1..=8 B 空管道写与 `PIPE_WRITE_CACHE`**（[kernel/src/pipe.rs](../../kernel/src/pipe.rs)、[kernel/src/fd.rs](../../kernel/src/fd.rs)、[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)）：
  - 在 `EXPRESS_ASM_CTX` 中缓存单写端小管道原始指针（`pipe_w_fd`、`pipe_w_buf`、`pipe_w_len_ptr`、`pipe_w_head_ptr`、`pipe_w_cow_ptr`、`pipe_w_readers_ptr`、`pipe_w_waiter_ptr`）与 `pipe_r_fd`（绕开 `fd < 64` 位图限制，完整覆盖 `lat_ctx 64p/96p`）。
  - `.Lasm_check_pipe_write` 校验 `len == 0 && cow_len == 0 && readers > 0 && count in 1..=8`，直接写入 `Ring::bytes`、发布 `IO_WAKE_HINT` 并对 `single_waiter` 执行 `<= 63` 公平预算截断；任何大写入/扩容或回退立即撤除 `pipe_w_fd`。
  - 新增 128 槽 `.bss` `PIPE_WRITE_CACHE`（零堆开销），以 `(family_gen, tid_idx, proc_idx, incarnation, fd_gen)`（经 `Table::mutation_gen()`）联合验真，并在 `switch_trap_globals_to_peer` 中仅对小管道直切（`b_pipe_r_fd != EXPRESS_INVALID_FD`）重武装对端 `pipe_w_*` 且以 `ctx.non_pipe_caches_dirty` 跳过纯管道切换中全部无关文件/Socket/信号缓存清空（11 处写点逐一审计补齐脏标记）。
- **活跃 FP 高速信号帧与 `trap.S` 对齐**（[kernel/src/signal_frame.rs](../../kernel/src/signal_frame.rs)、[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)）：新增不触碰 `$fcc` 的 LA64 LASX `is_zero_256_aligned`、RV64 14× `cbo.zero` 零清帧、`fp_regs_equal_256`、`fill_signal_frame_active_body`、64 B 对齐 `enter_in_trap` 与内联 `capture_trap_fp_fast`，并将 `lmbench sig_overhead` 进一步压至 `1.306 µs`（LA64）/ `1.779–1.834 µs`（RV64）。
- **子优先陷内 `clone3(435)` 与 `clone(220)` 直切**（[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/riscv64/user.rs](../../kernel/src/arch/riscv64/user.rs)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/arch/loongarch64/user.rs](../../kernel/src/arch/loongarch64/user.rs)）：实现 `try_in_trap_clone3_thread`（覆盖 `glibc-la` `clone3`）并在 `try_in_trap_clone_thread` 上按 `child_first = (flags & CLONE_DETACHED) == 0` 启用子线程优先执行（覆盖 `glibc-rv` 无 `CLONE_DETACHED` 的 `pthread_create`，同时保持 `musl` 带 `CLONE_DETACHED` 持 `__tl_lock` 场景为父优先），经 `set_user_fp_source_for_clone` 直接交接硬件 FP 归属并同步提升 `futex_handoff_limit = 1024` 与 `min_timer_deadline` 守卫。

### 2.4 Wave 4C：2-iov `musl` `readv` 快路径与 Socket Express 通道
- **2-iov 非空单页 `readv` 快路径**（[kernel/src/process.rs](../../kernel/src/process.rs) `express_vec_io`）：覆盖 `musl fread` `-r 1k`（`1023 + 1024 = 2047`）与 `-r 4k`（`4095 + 1024 = 5119`），拷贝前预校验两个用户可写页维持故障原子性，`iozone` 全四列提速 `+1.7%～+2.9%`（`musl freaders +5.5%`）。
- **Socket 控制与流式 I/O Express 通道**（[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/socket_io.rs](../../kernel/src/socket_io.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)）：
  - 将 `198`（`socket`）、`200`（`bind`）、`203`（`connect`）、`208`（`setsockopt`）、`209`（`getsockopt`）纳入 `EXPRESS_NON_IO_LUT`，新增 `express_getsockopt_i32`/`express_setsockopt_i32`（0 次页表遍历对比规范路径 5 次）与 `connect` AF_UNIX 拷贝前置 `domain == 1` 守卫，`netperf tcp_crr` 提速 **`+28.1%`**。
  - 新增 `Files::express_stream_socket_rw` + `express_stream_socket_io`（门控于 `ctx.rt_deadline == 0`，沿用 `try_fast_file_syscall` 流式计费而不触发管道 `.min(63)` 截断），将 `iperf` `basic_tcp`/`reverse_tcp`/`parallel_tcp` 全线提速 **`+18.1%～+18.7%`**（`parallel_tcp` 达 `75.8–79.4 Gbps`）。
- **RV64 `RT_GUARD_TICKS` 调优**（[kernel/src/process.rs](../../kernel/src/process.rs)）：结合 `glibc-rv` `hackbench` 单次不可抢占 `fork`/`exit` 实测耗时（`~313 µs`），将 RV64 `RT_GUARD_TICKS` 由 `1_500` 经 `2_200` 调整至 `3_500`（`350 µs`），LA64 维持 `15_000`（`150 µs`）。

## 3. 关键不变量与双架构差异

- **单核中断关闭与 `unsafe` 边界**：全部 `.bss` 缓存（`EXPRESS_ASM_CTX`、`FAST_FILE_CTX`、`PIPE_WRITE_CACHE`）仅在 `FastFileGuard` / `DirectSwitchGuard` 生命周期内单核 `SIE=0`/`CRMD.IE=0` 访问；`PIPE_WRITE_CACHE` 通过 5 元组代数键验证且每次重武装实时调用 `pipe.small_write_ptrs()` 读取当前 `Ring::bytes` 指针，绝不解引用悬垂/扩容前缓冲。
- **FP/FCC 与 `LASX`/`Zicboz` 隔离**：`is_zero_256_aligned` 在 LA64 上严格保存/恢复 `CSR.EUEN` 且不改写任何 `$fcc` 条件码寄存器；`set_user_fp_source_for_clone` 仅在 `save_user_fp_for_clone` 已将父线程 FP 拷贝至子 `UserContext` 且硬件寄存器仍持有子初始值时移交所有权。
- **双架构差异**：RV64 `glibc` 线程创建走无 `CLONE_DETACHED` 的 `clone(220)`（由 `try_in_trap_clone_thread` 触发子优先），LA64 `glibc 2.38` 走 `clone3(435)`（由 `try_in_trap_clone3_thread` 触发子优先）；LA64 `cyclictest-musl` 延续 Phase 34 的 `/etc/la-sched-compat.so` 系统调用转发层；RV64 10 MHz 时基下 `RT_GUARD_TICKS = 3_500`（`350 µs`），LA64 100 MHz 时基下 `RT_GUARD_TICKS = 15_000`（`150 µs`）。

## 4. 中途负向实验、回归拦截与修复留存

1. **Wave 4A 初版 `AnonVma`/`UserHeap` 上限与栈清零**：确认合理上限（`16/4` 与 `32/8`）及 `[MaybeUninit<FrameRange>; 128]` 消除栈零初始化后收益稳定。
2. **Wave 4B-1a/1b 零页预提升退化修复**：初版无条件预提升令 `lat_fs_0k_create` 无写即关造成浪费；改为自适应 `ctx.create_write_hint` + `demote_unused_zero_inline` 与 `O_CREAT` 门控后，`1k/4k/10k_create` 获 `+14%～+20%`（`+0.091` 离线代理分），仅 `0k_create` 有轻微 `-0.006` 权衡。
3. **Wave 4B-2 三处回归拦截与修复（`w4b2-pipe-sig` -> `w4b2b-fix`）**：
   - `simple_syscall` 回退（`0.11 -> 0.47 µs`）：`.Ltry_id_sys` 误去 `ctx_stride` 致 3072 次后耗尽 `budget` 退慢路径；恢复 `.Ltry_id_sys` 与 `.Ltry_asm_clock` 的 `ctx_stride` 后全复。
   - `simple_open_close` 回退（`2.83 -> 3.45 µs`）：`try_express_close_cached_leaf` 漏匹配 `NodePath::Shared(parent)`；补齐后全复。
   - `cyclictest musl-rv STRESS_P8` 毛刺（`3 -> 23 µs`）：单次 `hackbench` `fork`/`exit` 约 `170 µs` 击穿 `150 µs` 护窗；先升 RV64 `RT_GUARD_TICKS` 至 `2_200` 恢复全 `3 µs`。
4. **Wave 4B-3 三项负向/微退实验回退（`w4b3-lc-fs`）**：放弃 `clone(220)` `if live_after >= 3 { asm.budget = 0; }`、回退 LA64 `RT_GUARD_TICKS = 22_000` 至 `15_000`、移除冗余 `prearm_express_fresh_ram_fd` 副本。
5. **Wave 4C 四处回归拦截与修复（`w4c-full6` -> `p38-final`）**：
   - **`iperf parallel_tcp -20.1%`（`66.2 -> 53.0 Gbps`）**：`express_stream_socket_io` 误沿用管道公平逻辑（`cost = 32` + `peek_io_wake_hint().is_some()` + `.min(63)`），致 `iperf3 -P 5` 每写 2 路即强迫让渡；改为流式计费（`single_waiter ? 8 : shared_heavy_cost`，无 `.min(63)` 截断）后，反转为 **`+18.7%`**（`75.8–79.4 Gbps`，`basic_tcp`/`reverse_tcp` 同升 `+18.1%～+18.4%`）。
   - **`cyclictest glibc-rv STRESS_P8` 毛刺（`3 -> 93 µs`）与 `musl-la`（`3 -> 4 µs`）**：`express_stream_socket_io` 未门控于 `ctx.rt_deadline == 0` 在 `hackbench` 中批跑，且 RV64 `glibc` `hackbench` 单次 `fork`/`exit` 耗时达 `~313 µs` 击穿 `220 µs` 护窗；补齐 `ctx.rt_deadline == 0` 门控并将 RV64 `RT_GUARD_TICKS` 升至 `3_500`（`350 µs`）后，`glibc-la`、`glibc-rv`、`musl-la` 24/24 线程全部回到 **`Max = 3 µs`**。
   - **`netperf tcp_rr`/`udp_rr` 微退（`-3.3%`/`-2.9%`）**：`switch_trap_globals_to_peer` 在非管道切换中执行 `PIPE_WRITE_CACHE` 查表与 13 项分支清零；按 `b_pipe_r_fd != EXPRESS_INVALID_FD` 门控查表并去分支后收窄至 `-2.2%`/`-1.9%`，`netperf` 整体升至 **`1.042x (+4.2%)`**。
   - **默认特性死代码告警**：本地 6 组 Clippy 捕获无 `user-elf`/`disk-elf` 默认构建下 `set_user_fp_source_for_clone` 未使用；双架构补齐 `#[cfg(...)]` 后 6/6 Clippy `-D warnings` 全绿。

## 5. 实际验证证据（同一未提交快照，逐字节一致二进制）

- **源码快照**：`HEAD = 5d4a4b0` + 未提交 18 文件，`git diff -- kernel/src | sha256sum` = `b61fd17732154038d3ad49d6096e4894b5ae7e0294c8af57ba5f4c17c5d393e3`。
- **洁净 `make all` 与 Job 2 逐字节一致内核 SHA-256**：
  - `kernel-rv`：`6a9e4cfa814c4369c847ff1be68f6a0a0cc5d19ce32318018e824c34228d5c3b`
  - `kernel-la`：`4f43dbf08f2d7d62a3562097bc6a7b80db0b59416d6dc0ca7238911af086e06f`
- **本地静态与单测门禁（WSL2，`nightly-2025-05-20`）**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：PASS
  - `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**386/386 PASS**（+2 新单测）
  - `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**
  - 6 组 Clippy `-D warnings`（`riscv64imac`/`loongarch64-softfloat` × `default`/`contest`/`disk-suite`）：**6/6 PASS**（0 错误 0 警告）
- **远端 Job 3（官方镜像 `sha256:8d501be5...`，全部 27/27 双架构探针 + 洁净 `make all`，`284 s`）**：
  - 全部 **27/27** 通过：`abi-probe`（根堆峰 `1,131,824 B` / **`1,395,216 B < 1,400,000 B`**）、`pipe-probe`（RV64/LA64）、`pthread-probe`（双架构）、`vm`/`shared`/`exec`/`fd`/`nofile`（×2）/`msync`/`readv`/`fp`/`la-fp`/`la-fcc`/`ramfs` 及全部 11 项双架构 `trap-{illegal,breakpoint}` / `paging-{unmapped,text-write,ro-write,noexec}`；洁净 `make all` 产物与 Job 2 内核 SHA-256 逐字节一致。
- **远端 Job 1（全 6 套件 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 同条件 A/B，`634 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）**：
  - **对比 `w3b3k-final`（Phase 37 `5d4a4b0`）**：Weighted Perf Index **`103.68 (+3.68%)`**（84 项提升 `>= +5%`，37 项 `>= +30%`）
    - `lmbench`: **`1.059x (+5.9%)`**（离线公式代理 `272.311 -> 272.851 [+0.539]`：`lat_ctx_32k_2p..96p +75%～+112.3%`［LA64 `0.57–0.86 µs`、RV64 `0.76–0.77 µs`］、`sig_overhead +25.8%`［`1.306 µs` LA64］、`pipe_latency +18.7%`［`4.94 µs` LA64］、`lat_fs_1k/4k/10k_create +14%～+20%`）
    - `iperf`: **`1.086x (+8.6%)`**（离线公式代理 `47.567 -> 47.600 [+0.033]`：`basic_tcp +18.1%`、`reverse_tcp +18.4%`、`parallel_tcp +18.7%`［`75.8–79.4 Gbps`］）
    - `netperf`: **`1.042x (+4.2%)`**（四列 `+3.6%～+4.8%`，`tcp_crr +28.1%` 至 `24.9k–25.7k`）
    - `iozone`: **`1.023x (+2.3%)`**（离线公式代理 `159.309 -> 159.324 [+0.015]`，四列全正，`musl freaders +5.5%`）
    - `libcbench`: **`1.016x (+1.6%)`**（离线公式代理 `148.603 -> 148.706 [+0.103]`，四列全正，`b_pthread_createjoin_serial2 +43%`）
    - `cyclictest`: 16/16 阶段 `'success'`，`glibc-la` / `glibc-rv` / `musl-la` 24/24 `STRESS_P8` 线程 `Max = 3 µs`；`musl-rv` `STRESS_P8` 4/8 线程 `Max = 3 µs`、2 线程 `8 µs`、2 线程 `17 µs`（`Avg = 3.62 µs`，如实留存，不掩饰）。
    - **4 项公式套件合计增量**：**`+0.690`**。
  - **累计对比 `cd2c5d3`（官网 Run 19 `2780.6743`）**：Weighted Perf Index **`140.86 (+40.86%)`**（`lmbench 1.721x [+9.509]`、`libcbench 1.171x [+2.282]`、`iozone 1.192x [+1.261]`、`iperf 1.394x [+0.166]`、`netperf 1.142x`、`cyclictest 1.944x`，4 项公式套件合计离线代理 **`+13.218`**）。
- **远端 Job 2（与 Job 3 逐字节一致内核、官方只读原盘、官网参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`2125 s`，`rc=(0, 0)`）**：
  - **RV64 `DEFAULT ENTRY PASS`（24/24）**、`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 177/217`、LTP `5,064 + 5,142 = 10,206/0/0`、`cyclictest` 8/8 `'success'`、`root_namespace_frames_free = 248921` 平衡、只读盘 SHA-256 `2b59aee4...` 未变。
  - **LA64 `DEFAULT ENTRY PASS`（24/24）**、`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 179/217`、LTP `5,089 + 5,192 = 10,281/0/0`（四列合计 **`20,487/0/0`**）、`cyclictest` 8/8 `'success'`、`root_namespace_frames_free = 248826` 平衡、只读盘 SHA-256 `3cbeae10...` 未变。

## 6. 已知限制与后续工作

- `cyclictest musl-rv STRESS_P8` 在本次运行中出现单次相位毛刺（T:5/T:6 `Max = 17 µs`、`Avg = 3.62 µs`，仍远优于 `cd2c5d3` 的 `1071 µs`）；其余 3 列 24/24 线程全为 `Max = 3 µs`。
- `lmbench` `glibc-la` `fork_exit`（`690 µs`）/ `fork_execve`（`731 µs`）相对 `glibc-rv` 的 ~0.48 分差值经 `prof-w3b3k` 与静态 ELF 反汇编核实亦见于榜首参照（`glibc-la 68.499` vs `glibc-rv 68.975`），属官方静态 LA64 `glibc` 二进制固有特性。
- `lmbench` `bw_file_rd`/`bw_mmap_rd` 与 `libcbench` `b_string_*`/`b_regex_*`/`b_pthread_uselesslock` 等剩余差距均属纯用户态 CPU 计算项。
- 后续待用户审阅确认拆分提交并推送官网评测后，以官网真实分项明细决定是否需要针对性微调。
