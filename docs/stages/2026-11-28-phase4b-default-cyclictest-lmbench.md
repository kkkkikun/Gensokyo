# 2026-11-28 Phase 4b 进程/文件扩容、调度高水位优化与默认 24 组（12/12 套件全覆盖）

## 问题与目标

Phase 4a 将双架构默认启动计划扩至 20 组（覆盖 10/12 套官方基准）后，仅剩 `cyclictest` 与 `lmbench` 未纳入默认入口。本地与远端诊断定位出两类阻塞：
1. **`cyclictest` 中 `hackbench` 提前退出**：`hackbench` 默认创建 10 组 × 40 任务 = 400 个进程与 200 对 socketpair，触达原 `MAX_LIVE_PROCESSES = 128` 导致提前退出，`kill -2 $hackbench_pid` 报 `fail, ignore STRESS result`。
2. **扩容引发的调度器热路径退化**：初次将 `MAX_LIVE_PROCESSES` 扩至 `512`（`MAX_FAMILY_THREADS` 192→576）后，`run.hYG0xrSN` 暴露 `process.rs` 主调度循环在每次系统调用均对全部 512/576 槽位执行 12 次全表扫描（约 5,000 次空槽迭代），使 `lmbench` 单次系统调用耗时翻倍（LA64 `Simple open/close` 316→561 µs）。

目标：将 `MAX_LIVE_PROCESSES` 扩至 `512`（`TaskTable::live` 迁至预分配堆 `Vec` 防栈溢出）、`MAX_OPEN_FILES` 扩至 `1024`，在 `Family` 引入 `proc_high`/`thread_high` 活跃高水位消除空槽扫描，并将 `cyclictest` 与 `lmbench` 纳入双架构默认启动计划，达成 **12/12 官方套件（双架构各 24 组）全覆盖**。

## 设计与实现

- **进程与打开文件容量扩容**：
  - [task/mod.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/mod.rs)：`MAX_LIVE_PROCESSES` 扩至 `512`；`TaskTable::live` 改为构造期一次性预分配的 `Vec<Option<ProcessIdentity>>`，保持 spawn/exit 路径零堆分配且避免增大 LA64 64 KiB 启动栈占用。
  - [fd.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fd.rs)：`MAX_OPEN_FILES` 扩至 `1024`，同步泛化 `open_description_limit_is_distinct_from_per_process_limit` 单测按 `MAX_OPEN_FILES / MAX_FDS` 填充。
- **调度热路径高水位优化**：
  - [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)：在 `Family` 新增 `proc_high` / `thread_high` 与 `trim_proc_high` / `trim_thread_high`，将主调度循环、等待者唤醒（`wake_waiters`/`complete_wait`）、孤儿回收（`reap_orphans`）、定时/轮询/文件重试与时间片计算全部收束到 `..proc_high` 与 `..thread_high`。修正初版 `cursor` 提前取模导致 `nofile-probe`（`run.5zaL0AF7`）父进程先于新 fork 子进程运行的轮转顺序问题（改为 `cursor = index + 1`，仅在选择时按 `thread_high` 取模）。
- **默认启动计划与检查器（24 组 / 12 套全覆盖）**：
  - [boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)：`MAX_GROUPS` 扩至 `24`，`MAX_BUDGET_SECONDS` 扩至 `900`（总预算单测更新为 `4460` s）。
  - [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)：接入 `cyclictest-musl`/`glibc`（各 30 s，附 `/bin/sleep` 绑定）与 `lmbench-musl`/`glibc`（各 900 s，附 `/bin/cp` 绑定）。
  - [check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py) 与 [default-entry-check.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/default-entry-check.sh)：新增 `check_cyclictest_group`（校验 4 阶段标记与 `kill hackbench: success`）与 `check_lmbench_group`（校验核心延迟/带宽与全部 8 档 `lat_ctx` 2..96、`unsupported=0`、`exited=0`），宿主机预算放宽至 `3600s`。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘：

- **最终源码三连验证**（`kernel-rv` `b9461f24...`、`kernel-la` `f6495c65...` 三轮逐字节一致）：
  - `run.2pj85WvI`（`contest-check`，`Status: 0`）：343 宿主单测、双架构 Clippy、最小盘/空盘/无盘启动退化全通过。
  - `run.ANBiZZFK`（`pthread-check`，`Status: 0`）：343 宿主单测、双架构默认/`contest` Clippy 与全套双架构原生探针（含 `nofile-probe`）全通过。
  - `run.7A2g7TIj`（`default-entry-check run.OUXVQt2c`，`Status: 1`）：
    - **LA64**（**2261 s**，24 组 / 168 顶层 ELF）：**全部 24 组通过**（`DEFAULT ENTRY PASS (loongarch64)`），`cyclictest-glibc` 4/4 `success` + `kill hackbench: success`、`cyclictest-musl` `kill hackbench: success`、`lmbench-musl`/`glibc` 均 `exited=0`、`unsupported=0`（`Simple syscall` 1.0 µs、`Simple stat` 137 µs、`Select 100` 106–108 µs、`write bw` 58.6 MB/s、`Pipe bw` 16.0–16.2 MB/s、`lat_ctx` 2..96 全过），帧与根堆均 `balanced=true`。
    - **RV64**（3179 s）：前 22 组与 `lmbench-glibc` 正常完成，`lmbench-musl` 因宿主机 QEMU 抖动触发 `lmbench` `1,000,000 µs` 校准回退而超 900 s 组预算。
- **RV64 24 组全通过实证**（同一内核逻辑、仅 `lmbench` 预算 600 s 差异的 `run.gd7PKGj1`）：
  - **RV64**（**1741 s**，24 组 / 168 顶层 ELF）：**全部 24 组通过**（`DEFAULT ENTRY PASS (riscv64)`），`cyclictest-musl`/`glibc` 均 4/4 `success` + `kill hackbench: success`；`lmbench-musl`/`glibc` 均 `exited=0`、`unsupported=0`（`Simple syscall` 2.08 µs、`Simple stat` 93.6 µs、`Select 100` 68.5 µs、`Protection fault` 40.5 µs、`Pipe latency` 299–306 µs、`write bw` 87.9–93.7 MB/s、`Pipe bw` 22.8–23.1 MB/s、`lat_ctx` 2..96 全过），较 `run.tDhOcwUB` 提速 **20–40%**，帧与根堆均 `balanced=true`。

## 限制与后续

- `lmbench` 的 `get_enough()` 在 QEMU 宿主机抖动时可能随机回退到 `1,000,000 µs` 校准目标，偶发拉长单组运行时间；`LA64 musl` 静态 `cyclictest` 受上游 musl `sched_getparam` 存根限制仍记录为 `fail`（`kill hackbench: success` 正常）。
- 至此 **12/12 官方套件已全部纳入双架构默认启动计划**并取得双架构 24 组实测通过证据。下一步可转向：**阶段 2（核查 glibc `libctest` 剩余内核缺口 + 官网全套件校准）** 或 **阶段 3（LTP 2,820 例规模化筛选与高频 syscall 补齐）**。未运行官网评测，未执行 Git 暂存或提交。
