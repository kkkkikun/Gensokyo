# Phase 15：L0 页表批遍历、16 MiB `.bss` 块缓存、64 KiB 分块 ELF 加载与 A/B 标尺校准

## 问题与目标

- **背景**：`095bd1e`（Phase 14）在官网繁忙时段实测总分 **`2615.86`**（对比 `808cead` 早间低负载实测 `2637.01` 下降 `21.15` 分），暴露三项问题：
  1. `scripts/perf-score.py` 将 8 档 `lat_ctx_32k_*` 按等权计入 `lmbench` 几何平均，且未区分固定通过门槛分与封顶性能分，导致离线代理分差被严重高估（`+121.24 pts`）；
  2. 2 轮 ABBA 复测（`run.5m7ciem2`，同侧两轮抖动 `< 0.5%`）证实 Phase 14 在 RV64 上引入了真实局部退步（`iozone -5.0%`、`iperf -3.0%`）；
  3. 官网宿主机不同时段负载差异达 10%–20%，只有具备 **`>= +30%`** 确定性增幅的大跨度优化才能稳定穿透评测噪声。
- **目标**：校准离线评估标尺，定位并消除 RV64 退步与 LA64 陷内 TLB 刷新遗漏，聚焦 L0 页表批量单次遍历、16 MiB `.bss` 只读块缓存、64 KiB 分块 ELF 加载、`munmap` 批拆页与环回 Socket 零双遍历，拿到跨双架构可复现的 `>= +30%` 实测增幅。

## 关键设计与实现入口

1. **离线 A/B 标尺校准**（`scripts/perf-score.py`）：
   - 将 `lmbench` 的 8 档 `lat_ctx_*` 合并为单一分组几何平均权重；
   - 新增 `SUITE_BONUS_WEIGHTS` 并对单套件代理倍率做 `[0.5x, 2.0x]` 夹紧，同时统计 `>= +30%` 显著增幅项数；用新标尺重算 `run.RZUPJGBk` 代理分差由虚高的 `+121.24 pts` 收敛为 `+26.71 pts`。
2. **消除 `dispatch_fast_io` 栈帧膨胀与 L0 页表批量单次遍历**（`kernel/src/mm/paging.rs`、`kernel/src/mm/user.rs`、`kernel/src/file.rs`、`kernel/src/fs/ramfs.rs`、`kernel/src/process.rs`）：
   - 新增 `PageTables::find_l0_table`、`translate_l0_slot`、`clear_l0_slot`，并修复 `PageTables::unmap` 每页重复两遍 `find`；
   - `UserAddressSpace::copy_from_user` / `copy_to_user` 多页路径改用单次 L0 遍历（写入侧通过栈上 33 槽物理地址预检保证异常原子性），将 128 KiB 传输从 `64` 次完整页表遍历降至 `1` 次上层遍历；
   - 新增栈上 0 字节进程占用的 `UserL0Cursor`，将 `fast_read_regular_multipage` / `fast_write_regular_multipage` 以 `#[inline(never)]` 移出 `Files::dispatch_fast_io`；
   - 新增 `ramfs::Handle::fast_read_at` / `fast_write_at`，对 `Node::Memory` 单页读写绕开 4 层 `dyn FileSystem` 虚表与 `Rc::clone`；
   - 补齐 `kernel/src/process.rs` 陷内快速系统调用返回前的 `flush_pending_tlb`，覆盖 LA64 陷内 `copy_to_user` 触发 `resolve_demand_fault` 留下的 `pending_va_flush`。
3. **16 MiB `.bss` 只读块缓存与 64 KiB 分块 ELF 加载**（`kernel/src/block_device.rs`、`kernel/src/user_elf.rs`）：
   - `BLOCK_CACHE_SLOTS` 由 `512`（2 MiB）扩至 `4096`（16 MiB），`tags` 改为全零初始化（存储 `block + 1`，`0` 表示空），整块缓存落入 `.bss`（0 字节 ELF 磁盘体积、0 字节内核堆），覆盖 `libc.so + busybox + lmbench_all` 避免抖动；
   - `SegmentSource::File` 改为 64 KiB（`16 × PAGE_SIZE`，低堆时安全回退 4 KiB）分块预读，将 `execve` 期间 `ext4` inode/extent 重复解析降低 16 倍。
4. **环回 Socket L0 批量直传与 `munmap` 批拆页**（`kernel/src/socket_io.rs`、`kernel/src/mm/user_vm.rs`）：
   - 新增 `StreamRing::spare_slices_mut` / `advance_write`，TCP `socket_send` / `socket_recv` 直接调用 L0 批遍历版 `copy_from_user` / `copy_to_user`（消除 64–128 次页表遍历）；
   - UDP `State::Datagram` 保留 `free_bufs` 零 `memset` 复用，并按单页（走 2 槽软件 TLB `try_with_private_*_slice`）/多页（走 L0 批遍历 `copy_*_user`）分流；
   - `UserAddressSpace::unmap_region` 改为按 L0 批量 `clear_l0_slot`，并在 LA64 上使用 `record_va_flush` 替代无条件全 ASID `mark_tlb_dirty()`。

## 负向实验与排错记录

- **`run.5m7ciem2`（2 轮 ABBA，RV64 `iozone,iperf` vs `808cead`）**：证实 Phase 14 存在真实 RV64 退步（`iozone -5.0%`、`iperf -3.0%`），移出多页闭包并接入 L0 批遍历后 `run.1FtCcT3b` 退步收窄至 `iozone -3.2%` / `iperf -1.9%`。
- **`run.yT0eAAqU`（双架构 `net` vs `808cead`）**：实验性将单页 UDP（1458 B）全部改为 `copy_from_user`/`copy_to_user` 后，因跳过 2 槽软件 TLB 导致 RV64 UDP 额外下降至 `-11.7% ~ -14.8%`；随即恢复单页 UDP 走 `try_with_private_*_slice`、多页 UDP 走 L0 批遍历。

## 验证证据（基于 `095bd1e` 未提交工作区快照）

- **本地全套门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（`352/352` 宿主单测 + RV64/LA64 Clippy `-D warnings`）、双架构 `--features contest` Clippy `-D warnings`、`python3 -m unittest discover -s tests/regression -v`（`32/32`）全部通过。
- **远端 `pthread-check`（`run.bxK3sn6g`）**：**100% PASS**（`abi-probe` 根堆峰值 `< 1,400,000 B`，双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`fd`/`nofile`/`pipe` 探针与双架构 release 构建全过）。
- **远端定向 A/B（均以 `808cead` 为基线）**：
  - `run.GfWeUwX2`（LA64 `lmbench,iozone`，1 轮）：`lmbench +14.0%`（`glibc-la +19.5%`、`musl-la +8.8%`；**`fork_sh +55.4%`** `147.4 → 94.8 ms`、**`pipe_bw +35.1% / +34.8%`** `458 → 619 MB/s`、**`lat_ctx_32k_96p +187.8%`**、**`prot_fault +146.5%`**）、`iozone +9.9%`（`auto_record_rewrite +74.7%`）。
  - `run.FXpNzNAV`（双架构 `iperf,netperf,libcbench`，1 轮）：
    - `iperf`：**`+17.7%`**（`glibc-la +22.2%`, `musl-la +21.2%`, `glibc-rv +14.7%`, `musl-rv +13.0%`；**`parallel_tcp +40.2% ~ +43.1%`** `5250–6220 → 7500–8780 Mbps`、**`basic_tcp`/`reverse_tcp +36.6% ~ +37.4%`**）；
    - `libcbench`：**`+14.7%`**（`musl-la +25.7%`：**`b_pthread_createjoin_serial2 +95.9%`** `1.41 → 0.72 s`、**`b_malloc_bubble +87.4%`**、**`b_malloc_sparse +71.2%`**、**`b_pthread_createjoin_serial1 +70.6%`**、**`total_time +40.7%`**）；
    - `netperf`：**`+10.9%`**（四列 `+9.4% ~ +12.8%`）。

## 已知限制与后续工作

- 单页 UDP 回退至软件 TLB 快路径后已通过本地全检，尚未单独重跑 `net` A/B 与 24 组双架构 LTP 全量回归。
- 后续高收益方向仍包括：LA64 `fork_exit`（`7.64 ms` vs RV64 `1.08 ms`）根因剖析与优化、`lmbench` `musl` `file_write_bw` 补齐。
