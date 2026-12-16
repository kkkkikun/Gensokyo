# Phase 28：官网 `d8b430b` 三项回退根因定性与修复（RAMFS 节点配额、实时调度与轻载线程创建）

- 日期：2026-12-15
- 基准提交：`HEAD = d8b430b`（官网实测 `2613.18`，较 `7789382` `2662.88` 下降 `-49.70`）；本阶段改动叠加在未提交 Phase 27（LTP 余量扩容）工作树之上。
- 最终工作树：`git diff -- kernel/src | sha256sum` = `79828481b4c8d18b6437d1ab97f2a0fdc530db2f4713a29bd91aa54d305ab369`；全量 24 组双架构验收快照 `run.FXqJIsDX`（`logs/default-entry.jqKOi6IB`）。
- 固定镜像与工具链：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`rustc +nightly-2025-05-20`，QEMU 10.0.2（1 GiB RAM、`QEMU_SMP=1`、固定只读官方双盘资产 `run.FXpNzNAV`）。

> 结论边界：离线同机 ABBA 与整盘比值仅反映同宿主机方向与幅度，不等同官网换算分；实际官网分需经用户审阅、授权拆分提交并推送送测后确认。

---

## 1. 官网 `d8b430b` 实测现象与根因证据

官网实测 `d8b430b` 总分 **`2613.18`**（`7789382` 为 `2662.88`），其中三项性能出现明显异常（已如实录回 `docs/performance-scores.json` 与 `docs/performance-scores.md`）：

1. **`lmbench`（`198.67 → 156.86`，`-41.81`）**：
   - `musl-la` 升至 **`52.03`（`+1.91` 新高）**，但 `glibc-la`（`33.64`，`-14.73`）、`glibc-rv`（`39.62`，`-10.71`）、`musl-rv`（`31.56`，`-18.30`）大面积出现 `0.0`：
     - `lmbench-musl rv`：自 `fs latency 10k` 起全部 15 项（`10k`、`Pipe bandwidth`、`bw_file_rd*`、`bw_mmap_rd*`、`context switch 2..96`）为 `0.0`；
     - `lmbench-glibc rv`：仅 **`Select on 100 fd's`**（`mkstemp("/tmp/lat_selectXXXXXX")`）与 **`fs latency 0k..10k`**（`mkdir`）共 9 项为 `0.0`，其后零新建节点的 `Pipe bandwidth`～`context switch 96` 全部正常得分；
     - `lmbench-glibc la`：`fs latency 0k..10k` 全为 `1.0`（低于 `musl-la` 的 `1.076/1.093`），其后 `Pipe bandwidth`～`context switch 96` 共 13 项为 `0.0`。
   - **根因实锤**：`kernel/src/fs/overlay.rs` 与 `kernel/src/fs/ramfs.rs` 将帧支持 `RootState` 的节点上限硬编码为 **`nodes: 256`**（扣除系统与目录节点仅剩约 `225` 个可用节点）。反汇编官方只读盘 `/musl/lmbench_all` 的 `<mkfile>` 证实其不检查 `creat() < 0`（`-ENOSPC`），超限后 `write(-1)`/`close(-1)` 秒返 `-EBADF`，令 `benchmp` 误判创建极快而持续倍增文件数（历史服务器日志 `run.ONYwilzU` 曾见 `0k 598`、`run.aIzaifIo` 曾见 `0k 870` 且单组耗时翻倍至 `113 s`）。在 Phase 26 加速 `lat_fs` 后，`lmbench-musl rv` 撞上 `1200 s` 看门狗中止，不仅丢失后 15 项，还将约 225 个未清理临时文件遗留在共享 `RootState` 中堵死 `256/256` 节点，直接导致紧随其后的 `lmbench-glibc rv` 无法创建任何新文件（唯独 `lat_select` 与 `lat_fs` 得 `0.0`）；`lmbench-glibc la` 同理耗尽时间截断尾部 13 项。
2. **`cyclictest`（`15.74 → 12.00`，三列全部跌回基础分 `4.0`）**：
   - 同机比对 `run.mAiBweAp` vs `run.Bxke2qmf` 显示 `cyclictest` 整体 `-69.6%`，全部 `Max` 延迟从 `101–230 µs` 暴涨至 `2,069–4,691 µs`。
   - **根因**：Phase 22 在 `kernel/src/process.rs` 中将 `any_rt_waiters && current_prio == 0` 下的 `fast_budget` 从 `0` 放宽为 `remaining.min(4)`，使后台系统调用在实时唤醒到达后仍可批量延后退出。
3. **`libcbench` `glibc-rv` 单列回退（`34.47 → 30.62`，`-3.85`，其余三列均涨）**：
   - 同机比对显示 `glibc-rv` `b_pthread_createjoin_serial1` 回退 `-17.4%`（`0.19 → 0.23 s`）、`serial2` 回退 `-5.3%`。
   - **根因**：Phase 22 对所有 `CLONE_THREAD` 无条件设 `started: false` 并保留创建者游标，导致轻载 `pthread_create` + `pthread_join` 在父线程完成创建后即被抢占，增加额外切换开销。

---

## 2. 设计与实现

1. **帧支持 RAMFS 节点上限扩至 `8192`**
   - 入口：`kernel/src/fs/ramfs.rs`（`RamFs::with_backing`）、`kernel/src/fs/overlay.rs`（`RootState::new`）。
   - 不变量：仅对 `PageSource::Frames(..)` 放宽 `max_nodes` 至 `8192`（匹配 `96 MiB` 数据配额可同时容纳 `8192` 份 10 KiB 文件，峰值元数据约 `1.3 MiB`，`cleanup_names` 后全部归还）；`PageSource::Heap` 仍严格维持 `256` 上限，不改变堆测试夹具语义。新增宿主单测 `frame_backed_ramfs_supports_more_than_256_nodes_while_heap_stays_bounded`。
2. **恢复 `fast_budget = 0` 并引入 `rt_procs` 同进程提示**
   - 入口：`kernel/src/process.rs`（`run` 调度循环、`CLONE_THREAD` 分支）。
   - 机制与取舍：
     - 首轮 RV64 ABBA（`run.sb85Oatp`）证实仅恢复 `fast_budget = 0` 会使 `cyclictest STRESS_P8` 的 `T:3..T:7` 在首个 `set_robust_list` 后落到 400 个 `hackbench` 之后（`C: 0`）。
     - 在调度器已有的线程遍历中以零堆栈数组 `rt_procs: [u16; 8]` 收集含活跃实时线程（`sched_priority > 0`）的 `proc_idx`；同进程的 `SCHED_OTHER` 辅助线程（如 `cyclictest` 主线程及尚未完成 `sched_setscheduler` 的新子线程）获 `eff_prio = 1`（排在后台 `hackbench` `eff_prio = 0` 之前、严格低于所有 RT `eff_prio >= 2`），同时维持 `fast_budget = 0`，确保全部 8 条压力线程在 `< 3 ms` 内满额就绪且不延误任何实时唤醒。
3. **轻载 `CLONE_THREAD` 恢复无抢占创建**
   - 入口：`kernel/src/process.rs`（`started: self.thread_high <= 16`、`keep_slice_cursor` 仅在 `family.thread_high > 16` 生效）。
   - 仅在高争用（`> 16` 线程）时保留子线程启动优先，轻载 `libcbench` `pthread_create/join` 完全消除多余抢占。
4. **双架构差异**：三处修复位于架构无关的 `fs/ramfs.rs`、`fs/overlay.rs` 与 `process.rs`，RV64 与 LA64 共享完全一致的配额、调度与内存安全边界。

---

## 3. 实际验证证据

### 3.1 本地门禁
- `cargo +nightly-2025-05-20 fmt --all --check`、`make check`：**364/364** 宿主单测通过（含新增 `frame_backed_ramfs_supports_more_than_256_nodes_while_heap_stays_bounded`）；
- RV64 / LA64 `default`、`contest`、`contest,perf-profile` 6 组 Clippy `-D warnings` 零告警；
- **36/36** Python 回归测试通过。

### 3.2 定向远端 ABBA（`cyclictest,libcbench,lmbench` 对照 `d8b430b`）
- **首轮探索 RV64（`run.sb85Oatp`，未加 `rt_procs`）**：`glibc-rv` `b_pthread_createjoin_serial1` `+24.0%`、`serial2` `+12.1%`，`stress_p1_max` `+247%..+353%`，但暴露 `STRESS_P8` 仅 3–4/8 线程活跃，促使补充 `rt_procs`。
- **最终 RV64（`run.gHiMz5Tn`）**：候选版 `cyclictest-musl` 与 `cyclictest-glibc` `STRESS_P8` 均达 **8/8 满额采样**（`C: 1000..221`），全部 16 条压力线程 `Max = 204–298 µs`（基线 `d8b430b` 存在 `T:7 C:0` 与 `Max = 771 µs`）；`libcbench glibc-rv` `b_pthread_createjoin_serial1 +35.6%`（`0.25 → 0.19 s`）、`serial2 +19.8%`（`0.23 → 0.19 s`）；`lmbench` 完整持平（`0.996x`）。
- **最终 LA64（`run.rvh7qIE3`，退出 `0`）**：`cyclictest glibc-la STRESS_P8` **8/8 满额采样**，`Avg = 35–46 µs`、`Max = 2515 → 101–227 µs (+1007.9%)`；`libcbench glibc-la` `b_pthread_createjoin_serial2 +29.6%`、`serial1 +17.9%`；`lmbench musl-la +2.1%`（`pagefault +63.8%`、`prot_fault +18.6%`），整轮耗时 `141 → 130 s`。

### 3.3 远端安全探针与最终树全量 24 组双架构回归（串行）
- `ramfs-frame-check`（`run.rzJMZu6s`）：EXIT `0`（364/364 单测、`ramfs-probe`、`msync-probe`、`shared-probe`、`persistent-probe`）。
- `pthread-check`（`run.HK9og9rB`）：EXIT `0`（含 `abi-probe` 根堆峰值 `< 1.4 MiB`、`pipe-probe` 64 次公平让出、`nofile-probe` 双架构）。
- `default-entry-check run.FXpNzNAV`（`run.FXqJIsDX`，`logs/default-entry.jqKOi6IB`，退出 `0`）：
  - **RV64（`1812 s`，QEMU=0）**：`DEFAULT ENTRY PASS (riscv64)` **24/24**，`ltp-musl = 5,064/0`、`ltp-glibc = 5,142/0`、`libctest-musl = 217/217`、`balanced=true`。
  - **LA64（`1634 s`，QEMU=0）**：`DEFAULT ENTRY PASS (loongarch64)` **24/24**，`ltp-musl = 5,089/0`、`ltp-glibc = 5,192/0`、`libctest-musl = 217/217`、`balanced=true`。
  - **LTP 合并**：`ltp-musl = 10,153`（`+153` 余量）、`ltp-glibc = 10,334`（`+334` 余量），四列 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**。
  - **现场自证 `nodes: 8192`**：`run.FXqJIsDX` LA64 `lmbench-glibc` 的 `lat_fs 0k` 实际达到 **`234` 份文件**（已超过原 `256 - 31 = 225` 硬上限），在新配额下零 `-ENOSPC` 平滑完跑（`21,824 / 32,018`），紧接 `Pipe bandwidth = 715.11 MB/sec` 正常完成。
  - **整盘离线性能对照**：
    - 对比 `d8b430b`（`run.Bxke2qmf`）：加权指数 **`103.63 (+3.63%)`**，其中 `cyclictest` **`2.450x (+145.0%)`**（`stress_p1_max` 三列从 `2736–3742 µs` 降至 `103–182 µs`，`stress_p8_active_threads` 全员 8/8），`libcbench glibc-rv` `b_pthread_createjoin_serial1 +29.3%`、`serial2 +12.7%`，`netperf +2.2%`。
    - 对比 `7789382`（`run.mAiBweAp`）：加权指数 **`127.81 (+27.81%)`**——`lmbench` **`1.683x (+68.3%)`**（四列 `+55.6%..+80.2%`，25/25 指标完整正值）、`libcbench` **`1.104x (+10.4%)`**（四列全正：`glibc-la +22.8%`、`glibc-rv +5.4%`、`musl-la +6.1%`、`musl-rv +8.2%`）、`netperf +6.1%`、`iozone +3.6%`、`iperf +1.3%`。

---

## 4. 已知限制与后续工作

- 单核 QEMU TCG 仍受宿主机 Linux CFS 瞬时抢占影响，`cyclictest` 偶发单个 `~0.8 ms` 宿主机毛刺无法通过客体内核完全消除；
- Phase 27（LTP 余量扩容）与 Phase 28（官网三项回退根治）目前均保留在未提交工作树中，待用户审阅并明确授权拆分提交及推送至官网复测。
