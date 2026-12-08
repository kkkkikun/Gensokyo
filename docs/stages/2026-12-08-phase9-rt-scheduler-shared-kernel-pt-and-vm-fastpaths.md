# 阶段九：O(RT) 实时调度、共享内核页表子树与 VM/网络热路径优化（2026-12-08）

## 1. 问题与目标

基于 `a9b8cbd` 的官网成绩单（总分 `2484.08`，较 `4798c8d` 的 `2456.90` 提升 `+27.18`）与 GitHub Actions 完整双架构官方盘验证日志（run `47757440990`，双架构 `24/24` 组、`606/606` LTP 全通过），定位出以下 4 项核心性能瓶颈：

1. **`cyclictest` 压力项退化（`12.22`）**：400 进程 `hackbench` 并发下，`STRESS_P8` 中 `T:1..7` 全部饿死 `C:0`、`STRESS_P1 Avg` 高达 `418–603 µs`；根因为每次 RT 唤醒仍需扫描 `400+` 非实时线程、全部进程定时器与 `FileWaiting` 队列，且新创建线程与 RT 抢占会旋转普通轮转游标。
2. **`lmbench` `fork+exit` / `fork+execve` / `rt_sigaction` / `glibc fstat` 偏慢（`192.06`）**：`UserAddressSpace::share_kernel_half` 每次 `fork`/`execve` 都调用 `copy_leaves` 递归克隆全部 1 GiB 内核页表叶子；`fork_cow` 为子进程急切建立全部用户 PTE；`rt_sigaction(134)` 未走陷阱内快路径；`newfstatat(79)` 陷阱内快路径未覆盖 `AT_EMPTY_PATH`。
3. **物理页分配与用户帧双清零**：`FrameAllocator::allocate` 逐位取模扫描位图；`resolve_demand_fault` / `madvise_range` / `map_region` 在 `allocate_user_frame()` 清零后重复清零，COW/文件页全页拷贝前亦先清零；`map_region` 对已知空闲的 `[MMAP_BASE, MMAP_END)` 区间逐页执行页表遍历。
4. **回环 UDP 突发分配与路由查找**：`DATAGRAM_POOL_CAP = 64` 低于 256 包突发窗口导致内核堆频繁分配，connected UDP 每包线性扫描 `Network::bound`。

## 2. 设计理由与关键改动

1. **O(RT) 实时快速调度与定时器门控**（`kernel/src/process.rs`）：
   - 维护最多 64 槽位的 `rt_slots` 列表：当 `rt_len > 0 && !rt_overflow && !any_timers` 时，在 `run_family` 顶部仅扫描 `rt_slots` 唤醒到期 `ClockSleeping` 并直接选中最高优先级就绪 RT 线程，完全跳过 `400+` 非实时线程与 `has_file_wait` 遍历。
   - 新增 `any_timers` 门控，仅在 `setitimer(103)` / `timer_settime` 成功设置后才扫描进程定时器表。
   - 对 `!thread.started` 新创建线程给予一次性启动优先（`eff_prio = 1`），且 RT/首次启动线程退出时不推进普通 `SCHED_OTHER` 的轮转 `cursor`。
   - RT 线程睡眠期间限制 `has_file_wait` 单轮最多服务 2 个等待者，并在达到 `rt_earliest_deadline` 时立刻跳出。
2. **共享不可变内核页表子树与惰性子进程 PTE `fork_cow`**（`kernel/src/mm/paging.rs`、`kernel/src/mm/owned.rs`、`kernel/src/mm/user.rs`、`kernel/src/mm/user_vm.rs`、`kernel/src/process.rs`）：
   - 新增 `PageTables::share_kernel_mappings`：在 `Sv39` 上直接共享 L2 槽位 `1..512`（`>= 1 GiB`），在 `LoongArch48` 上直接共享 `PGDH`、`PGDL L3[1..512]` 与 `L3[0].L2[1..512]`，仅拷贝 `[0, USER_VA_END)` 内的少量 MMIO 叶子。
   - `OwnedTableStore::read` 在 `borrowed_kernel` 置位后允许只读遍历 `FramePool` 内的共享内核表页，`write` 仍严格要求 `owns(table)`，保证所有权与只读边界不破坏。
   - 为 `UserPage` 增加 `mapped: bool`（利用既有填充字节，零内存增量）；生产模式（`!eager_anonymous()`）下 `fork_cow` 不急切安装子进程 PTE，由 `resolve_demand_fault`（带 8 页 fault-around）与 `resolve_cow_fault` 按需安装；`translate_user` / `logical_mapping_at` 透明回退至逻辑页元数据以兼容 `copy_from_user` 与共享 `futex` 键解析；非 shadow-table 模式下跳过 `fork` 前的 `restore_kernel()`。
3. **陷阱内信号与 `AT_EMPTY_PATH` 快路径**（`kernel/src/process.rs`、`kernel/src/syscall.rs`、`kernel/src/file.rs`）：
   - 在 `FastFileCtx` 增加 `signals` / `thread_signals` / `single_threaded`，提供 `try_fast_signal_syscall` 陷阱内直通处理 `rt_sigaction(134)` 与无待决信号时的 `rt_sigprocmask(135)`。
   - 为 `dispatch_fast_io` 的 `newfstatat(79)` 补齐 `AT_EMPTY_PATH` 空路径直通分支（与 `statx(291)` 对齐）。
4. **物理页 64 位位图扫描、消除双清零与 UDP 路由缓存**（`kernel/src/mm/mod.rs`、`kernel/src/mm/user.rs`、`kernel/src/mm/user_vm.rs`、`kernel/src/socket_io.rs`）：
   - `FrameAllocator::allocate` 改为按 `u64` 字使用 `(!word).trailing_zeros()` 查找空闲位（消除逐位 `% total` 除法）。
   - 拆出 `allocate_user_frame_uninit()` 供全页拷贝路径（COW break、`clone_into`、文件私映）使用，并移除 `resolve_demand_fault` / `madvise_range` / `map_region` 中对已清零帧的二次 `zero_identity`。
   - `map_region` / `map_shared_frames` 在 `!replace && !eager_anonymous()` 且 `[MMAP_BASE, MMAP_END)` 经 `page_range_free` 确认空闲时跳过逐页 `owned_page` + `mapping_at` 扫描。
   - `DATAGRAM_POOL_CAP` 从 `64` 提至 `512`，并在 `Network` 增加 `bound_gen`、在 `State::Datagram` 增加 `cached_route` 缓存以跳过 connected UDP 的重复路由扫描。

## 3. 实际验证证据（未提交工作区快照）

以下全部在远端固定镜像（`nightly-2025-05-20` + QEMU 10.0.2）复用缓存官方盘 `run.v7teEeyK` 执行：

- **双架构快速门禁 `pthread-check`（`run.gy2tvATG`）**：`cargo fmt --check`、`352/352` 宿主单测、双架构 `clippy -D warnings`、`pthread-probe`、`thread-probe`、`proc-stat`、`abi`、`fd-probe`、`nofile-probe`、`pipe-probe`、`make all` 全绿通过。
- **`cyclictest-baseline`（`run.DBjvuQxk`）**：
  - RV64 `STRESS_P1`：`Min 159 -> 10 µs`、`Avg 418 -> 209 µs`；`STRESS_P8` 从 `T:1..7` 全 `C:0` 恢复为 **8 线程 `T:0..7` 全部正常调度**（`Min 9–34 µs`，`Avg 246–305 µs`）。
  - LA64 `glibc` `STRESS_P1`：`Min 111 -> 8 µs`、`Avg 532 -> 255 µs`；`STRESS_P8` 恢复 **8 线程 `T:0..7` 全部运行**（`Min 7–11 µs`，`Avg 210–296 µs`）。
  - LA64 `musl` 审计确认无任何 `sched_*` 未支持调用（系官方盘 `musl` `libc.so` 用户态 `sched_getparam -> -ENOSYS` 存根）。
- **`lmbench-baseline`（`run.v4JzWQiT` vs 同服务器 `run.Tq3wz7rN`）**：
  - `Process fork+exit`：RV64 musl `1959 -> 1260 µs`（`-36%`）、RV64 glibc `2592 -> 1948 µs`（`-25%`）、LA64 musl `3562 -> 2221 µs`（`-38%`）、LA64 glibc `5294 -> 4068 µs`（`-23%`）。
  - `Process fork+execve`：RV64 musl `2200 -> 1493 µs`（`-32%`）、RV64 glibc `2912 -> 2296 µs`（`-21%`）、LA64 musl `3936 -> 2622 µs`（`-33%`）、LA64 glibc `5860 -> 4606 µs`（`-21%`）。
  - `Signal handler installation`：RV64 `~4.9 µs`、LA64 `~3.0 µs`（较此前 `~11–14 µs` 快 `3–4×`）；`glibc Simple fstat` `5.53 µs` 与 `musl` 持平。
  - 四列均 `exited=0`、`unsupported=0`、帧/堆平衡。
- **`libcbench-baseline`（`run.yKI8WwLQ`）**：四列 27/27 全过（`glibc-la` `2.05 -> 1.96s`、`glibc-rv` `4.04 -> 3.82s`，`musl` 基本持平，帧/堆平衡）。
- **`net-baseline`（`run.ghbHV1cu`）**：四列 `netperf 5/5 + iperf 6/6` 全过、`unsupported=0`、帧/堆平衡。
- **`iozone-suite`（`run.1lpTvkHs`）**：四列 `7/8` 实测项全过（仅上游二进制不含 `pwritev/preadv`）、`unsupported=0`、帧/堆平衡（随后恢复 `pread64`/`pwrite64` 的 4 KiB 单次上限以保持 `positioned-probe` 既有契约）。

## 4. 已知限制与后续方向

- 尚未在 GitHub Actions 跑本阶段完整的 24 组双架构 `default-entry` 全量回归（待提交推送后触发 `ci-official.yml`）。
- `libcbench` 中 `musl` 的 `b_pthread_createjoin_serial*` 仍占约 50% 耗时，后续可针对 `UserAddressSpace::pages` 批量区段结构与 `clone(CLONE_THREAD)` / `futex` 进一步优化。
- 上述远端实测结果来自共享宿主机，不能直接等同于官方评测平台得分。
