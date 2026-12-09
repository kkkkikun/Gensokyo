# 阶段十：同机 A/B 性能评测体系、内核态 `perf-profile` 剖析与热点定向优化（2026-12-08）

> 基线提交：`a735730`（同机性能对照基线为官网上一高分版本 `a9b8cbd`，`2484.08`）  
> 状态：全部改动留在未提交工作区，待用户审阅授权后提交/推送。

## 1. 问题与目标

官网第 11 轮成绩（`a735730`）总分 `2472.44`，较 `a9b8cbd`（`2484.08`）回退 `-11.64`（`cyclictest 12.22 -> 14.87`，但 `lmbench 192.06 -> 187.79`）。复盘暴露两大工程短板：
1. 缺少自动提取 6 大性能套件全量指标、检测子项回退并同机交错对比（消除共享宿主机负载波动）的评测工具；
2. 缺少按系统调用/事件/调度器分解精确耗时占比的内核剖析手段。

## 2. 新增性能工程工具

- [scripts/perf-score.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/perf-score.py) 与 [tests/regression/test_perf_score.py](file:///w:/home/kikun/Competition/core/Gensokyo/tests/regression/test_perf_score.py)：解析 6 套件（`lmbench`/`iozone`/`libcbench`/`iperf`/`netperf`/`cyclictest`）四列全量指标，支持多轮中位数聚合、自动回退告警（`<= -5%`）与按官网权重估算的离线加权指标（`Weighted Perf Index` / `Offline Proxy ΔScore`，明确区分于官网判分）。
- [scripts/perf-ab.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/perf-ab.sh) 与 [scripts/remote.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/remote.sh) `perf-ab`：同次远端任务内打包当前工作区与任意基线 commit（`git archive`），使用完全一致的最小性能 `boot-plan` 与 `FEATURES=contest` 编译，只读官方盘每架构仅解压一次，按 `A -> B`（多轮 `ABBA`）同机交错运行并自动输出 Markdown/JSON 报告。
- [kernel/src/perf_prof.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/perf_prof.rs)、[scripts/perf-profile.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/perf-profile.sh) 与 `remote.sh perf-profile`：仅在 `--features perf-profile` 下编译的零开销静态 `.bss` 计数器，按测试组输出 `user / fast_sys / slow_evt / sched` 占比、事件分布及 Top-15 系统调用（快/慢路径次数与平均微秒）。

## 3. 基于剖析数据的定向优化

依据 `run.U2VpB9Xx`（LA64 6 套件全量剖析）及多轮同机 `perf-ab` 定位并实施以下优化：

1. **修复 `fork_cow` 惰性映射在 `glibc` 与 `iozone -t 4` 上的缺页风暴**（`kernel/src/mm/user.rs`、`kernel/src/process.rs`、`kernel/src/arch/*/user.rs`）：
   - `fork` 后立即调用 `premap_lazy_window` 预映射子进程 `PC`（`[-4, +12]`）、`SP`（`[-4, +4]`）与 `TLS`（`[-2, +2]`）热窗口；
   - 将惰性 `fork` 缺页的 fault-around 扩至双向 `[-4, +28]`（128 KiB）。
2. **双架构按需缺页 TLB 精准化**（`kernel/src/arch/*/paging.rs`、`kernel/src/mm/user.rs`、`kernel/src/process.rs`）：
   - RV64 Sv39 不缓存无效（`V=0`）PTE，`resolve_demand_fault` 免刷 `sfence.vma`；
   - LA64 STLB 按 8 KiB 双页缓存负表项，保留 `resolve_demand_fault` 的 `tlb_dirty` 标脏以保证 fault-around 邻页与内核态写入的 TLB 一致性（由 `run.OAZolVGW` `proc-stat` 捕获并经 `run.LLpQobyR` 验证）。
3. **2 槽软件 micro-TLB 与 `ZERO_PAGE` 陷内直读**（`kernel/src/mm/user.rs`）：
   - micro-TLB 从 1 槽扩至 2 槽（仅增 24 B），消除 8 KiB 双页写与 `iovec`/数据交替抖动；
   - `try_with_private_read_slice` 遇未物化 `Reserved` 页直接提供静态 `ZERO_PAGE` 切片，避免 `bw_pipe` / `lmdd` 反复退回慢路径。
4. **惰性按需零页 `brk()`、128 KiB 堆预取与 LIFO `mmap_cursor` 复用**（`kernel/src/mm/user.rs`、`kernel/src/mm/user_vm.rs`、`kernel/src/syscall.rs`）：
   - 生产模式 `map_heap_page` 插入 `UserFrame::Reserved`（`mapped: false`），`brk()` 仅在实际退页/脏表时按 ASID 刷新（消除 `libcbench-glibc` `brk` `343 ms / 14.5%` 瓶颈）；
   - `heap` 按需缺页预取扩至 `32` 页（128 KiB）；`unmap_region` 在尾段释放时回绕 `mmap_cursor`，消除 `libcbench-musl` 2,555 次 `pthread` 栈跨 168 个 L0 页表的分配与 `owns()` 膨胀。
5. **高频系统调用与调度器热路径**（`kernel/src/syscall.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`）：
   - `clock_gettime` / `gettimeofday` 改走 `try_with_private_write_slice` 命中 2 槽 micro-TLB；
   - 放开多线程 `rt_sigprocmask(135)` 陷内直通（消除 `libcbench` `15,093` 次慢路径陷阱）；
   - 将 `setsockopt(208)` / `getsockopt(209)` 及无等待者时的 `close(Pipe/Socket)` 接入 `dispatch_fast_io`；
   - `run_family` 的 `has_file_wait` 改为从 `cursor` 轮转扫描并在独占唤醒时直接交接跳过第三轮全表扫描（针对 `lmbench` 调度占 `36.3%`）。

## 4. 实际验证证据（未提交工作区快照）

- **本地静态与回归门禁**：`cargo fmt --all --check`、`make check`（`352/352` 宿主单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` 与 `contest,perf-profile` Clippy、Python 回归 `32 tests OK`。
- **服务器双架构全套功能门禁 `pthread-check`（`run.LLpQobyR`，退出码 `0`）**：双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi`（堆峰值 `< 1.4 MiB`）/`msync`/`fd`/`nofile`/`pipe` 与 `make all` 全部通过。
- **服务器双架构 6 套件全量同机 A/B（`run.NeyuQQ6Q`，对比 `a9b8cbd`，只读官方盘 `run.v7teEeyK` 哈希不变，退出码 `0`）**：
  - **Weighted Perf Index**：**`111.02`（`+11.02%`）**；离线加权分差 **`+57.86 pts`**（181 项显著提升，6 大套件综合全线正增长）：
    - `lmbench`：**`+11.7%`**（`glibc-la +3.3%` / `glibc-rv +16.2%` / `musl-la +10.2%` / `musl-rv +17.5%`）
    - `iozone`：**`+6.3%`**（`glibc-la +5.1%` / `glibc-rv +15.1%` / `musl-la -0.8%` / `musl-rv +6.3%`）
    - `libcbench`：**`+13.4%`**（`glibc-la +17.6%` / `glibc-rv +12.5%` / `musl-la +16.5%` / `musl-rv +7.2%`）
    - `iperf`：**`+2.4%`**（`glibc-la +5.5%` / `glibc-rv +0.2%` / `musl-la +5.0%` / `musl-rv -0.8%`）
    - `netperf`：**`+8.2%`**（`glibc-la +11.2%` / `glibc-rv +8.3%` / `musl-la +5.2%` / `musl-rv +8.0%`，`TCP_CRR +96.3%`）
    - `cyclictest`：**`+48.7%`**（`glibc-la +155.4%` / `glibc-rv +62.0%`）

## 5. 已知限制

- `run.NeyuQQ6Q` 与 `run.LLpQobyR` 之间仅增加 LA64 `resolve_demand_fault` `tlb_dirty` 标脏（RV64 代码完全一致），离线指标不直接等同于官网最终得分；尚未在本工作区快照上重跑完整 24 组含 606 例 LTP 的 `default-entry-check`（可在推送后由 GitHub Actions `ci-official` 复核）。
