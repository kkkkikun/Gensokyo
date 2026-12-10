# Phase 14：O(1) 管道/Socket 直接交接、LA64 精准 `invtlb 0x5`、匿名 `mmap` 快路径与批量页 I/O

## 问题与目标

- **背景**：`808cead` 官网实测总分 **`2637.01`**，其中 5 项功能分已全部拿满（`basic 408` + `busybox 216` + `libctest 434` + `lua 36` + `ltp 1000.0000` = `2094 / 2094`），唯一涨分空间集中在 6 大性能套件（当前合计 `543.01` 分）。
- **目标**：基于 `perf-profile`（`run.V4CrHErT`）实测热点，在不破坏 POSIX/Linux 语义与 `abi-probe` 根堆峰值门禁（`< 1,400,000 B`）的前提下，集中攻克调度、缺页/TLB、匿名 `mmap`、环回 Socket 流缓冲与 `ramfs` 批量读写五大热路径，并用同机 A/B 确认双架构收益。

## 热点基线与关键设计

1. **调度器 `wait_event_dirty` 与 O(1) 管道/Socket 直接交接**（`kernel/src/pipe.rs`、`kernel/src/socket_io.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`）：
   - `run.V4CrHErT` 显示 `lmbench` 调度占 `45.1%–46.4%`（`27.3–29.2 s`，均次 `36–37 µs`），根因为无新子进程退出时 `wake_waiters()` 仍做 O(N²) 扫描，且 `FileWaiting` 阻塞接力需 4 遍 O(N) 扫描。
   - 新增 `Family::wait_event_dirty`，仅在进程退出、停止/继续或 `wait4` 入队时置位。
   - 在 `pipe::Shared` 与 `Socket` 中增加 `read_waiter`/`write_waiter` 提示（`u16`）与单核原子 `IO_WAKE_HINT`。当无 RT 线程、无定时器、无其他就绪线程（`ready_snapshot <= 1`）且连续交接 `< 64` 次时，当前线程进入无超时 `FileWaiting` 后直接 O(1) 服务并切换至刚被唤醒的对端线程，切换前结算旧线程 `cpu::finish()` 与 `user_identity_clear()`。
2. **匿名 `mmap` 零开销快路径与自适应缺页预取**（`kernel/src/mm/user_vm.rs`、`kernel/src/mm/user.rs`、`kernel/src/file.rs`）：
   - `run.V4CrHErT` 显示 `libcbench-musl` 中 `PF_Other` 占 `24.2%`（`126.1 µs/次`）、`munmap` `6.8%`、`mmap` `6.4%`。
   - 新增 `UserAddressSpace::map_anonymous_private`，对惰性 `MAP_PRIVATE | MAP_ANONYMOUS` 跳过 4 KiB 栈清零与临时 `Vec` 分配。
   - 匿名 `Reserved` 页改为自适应顺序预取：仅当前一相邻页已映射时触发 64 KiB（16 页）正向集群预取，稀疏访问与 `musl` 单页线程栈仅物化 1 页，大幅减少无效清零与 `munmap` 拆除。
3. **LA64 缺页精准 8 KiB 范围 `invtlb 0x5`**（`kernel/src/mm/user.rs`、`kernel/src/user.rs`）：
   - 双架构差异：RV64 Sv39 硬件不缓存 `V=0` 无效页表项，缺页填充零刷新；LA64 STLB 缓存 8 KiB 双页槽负表项，此前 `resolve_demand_fault` 统一设置 `tlb_dirty = true` 导致每次缺页冲刷整个 ASID。
   - 改为用单核全局原子变量（0 字节/进程，不增加 `UserAddressSpace` 尺寸）记录待刷新 `[lo, hi]`（跨度 `> 128 KiB` 时退化为 `tlb_dirty`），在 `ActiveRoots` 恢复用户态前按 8 KiB 步长执行 `invtlb 0x5`，保留热代码/栈/`libc` STLB。
4. **`StreamRing` 环回流缓冲与 `ramfs`/`vfs` 批量页读写快路径**（`kernel/src/socket_io.rs`、`kernel/src/mm/shared.rs`、`kernel/src/fs/{ramfs,vfs,overlay,procfs}.rs`、`kernel/src/file.rs`）：
   - 用 2 的幂切片环形缓冲 `StreamRing` 替换 `State::Connected.rx` 的 `VecDeque<u8>`（块 `copy_from_slice` 写 + O(1) 位与 `discard` 读）。
   - 将 `pread64(67)`/`pwrite64(68)` 纳入多页陷内直通快路径，并为 `RamFs` 新增 `read_at_pages`/`write_at_pages`（通过 `FileSystem` trait 透传至 `OverlayFs` / `ReadOnlyProc`），使大块读写合并为单次校验、单次 `RefCell` 借用、单次 `resize_for_write` 扩容与时间戳更新，同时恪守 `SharedPage` 不构造共享/可变 Rust 引用的安全不变量。

## 排错与修正记录

- **`run.bXYs9Ly7`（`cand` 720 s 超时）**：`wait4` 进入 `State::Waiting` 时未同步置 `family.wait_event_dirty = true`，导致 `WNOHANG` 或已退出子进程未被首轮 `wake_waiters()` 回收；补齐置位后 `run.UidIZ7gM` 正常完成且 `lmbench +30.3%`、`netperf +18.0%`。
- **`run.UIQZubmj`（`abi-probe` 根堆峰值 `1,409,296 >= 1,400,000`）**：`pending_va_flush: Option<(usize, usize)>` 内联在 `UserAddressSpace` 导致 `512` 槽位增加约 `12 KiB`；移至单核全局静态原子变量（0 字节/进程）后 `run.kv3jChHu` 全绿。

## 验证证据（基于 `808cead` 工作区快照）

- **本地检查**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（352/352 宿主单测 + RV64/LA64 Clippy `-D warnings`）、双架构 `--features contest` Clippy `-D warnings`、`python3 -m unittest discover -s tests/regression -v`（32/32）全部通过。
- **远端 `pthread-check`（`run.kv3jChHu`）**：**100% PASS**（`abi-probe` 堆峰值 `< 1,400,000 B`、双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`fd`/`nofile`/`pipe` 探针与双架构 release 构建全过）。
- **远端双架构 6 性能套件同机 A/B（`run.RZUPJGBk`，对比 `808cead`，1 轮）**：
  - **Weighted Perf Index**：**`123.09 (+23.09%)`**，离线加权代理分差 **`+121.24 pts`**（仅离线自测方向指标，非官网实测分）；RV64 6 套件耗时 `708s → 476s`；204 项显著提升：
    - `lmbench`：**`+41.1%`**（`glibc-la +39.5%`, `glibc-rv +52.4%`, `musl-la +26.4%`, `musl-rv +47.6%`；RV64 `lat_ctx_32k_96p` `326–332 → 44.5–45.5 µs`，LA64 `275–276 → 90.5–94.1 µs`，LA64 `prot_fault` `2.36 → 0.30 µs`）
    - `libcbench`：**`+15.5%`**（`glibc-la +13.9%`, `glibc-rv +11.8%`, `musl-la +25.1%`, `musl-rv +11.7%`）
    - `netperf`：**`+14.7%`**（`glibc-la +21.1%`, `glibc-rv +9.3%`, `musl-la +18.0%`, `musl-rv +10.8%`）
    - `iozone`：**`+4.8%`**（`glibc-la +12.2%`, `musl-la +11.0%`, `glibc-rv -1.3%`, `musl-rv -1.8%`）
    - `iperf`：**`+2.0%`**（`glibc-la +6.3%`, `musl-la +5.1%`, `glibc-rv -1.3%`, `musl-rv -1.9%`）
    - `cyclictest`：**`+81.4%`**（`glibc-la +39.5%`, `glibc-rv +114.7%`, `musl-rv +99.4%`；`musl-la` 原盘静态 `cyclictest` 存根限制维持不变）

## 已知限制与后续工作

- 本轮按用户要求未在提交前额外执行 24 组双架构 LTP 全量回归（直接推送至官网实测检验）。
- 单轮 QEMU TCG 下 `cyclictest` 与 RV64 `iozone`/`iperf` 存在小幅宿主机调度抖动；后续将根据官网实测结果决定下一轮针对性优化方向。
