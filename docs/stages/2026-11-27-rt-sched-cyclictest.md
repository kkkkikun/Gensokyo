# 2026-11-27 Phase 3c 实时优先级调度、`AF_UNIX` `socketpair` 与 `cyclictest` 原盘基线

以本地里程碑提交 `ed1c7eb`（及工作树 Phase 3b 增量）为基础，对只读官方原盘 `cyclictest_testcode.sh` 与 `hackbench` 进行基线摸底与机制补齐。

## 基线定位与实现

- **本地 RV64 基线**（`logs/phase3c-cyclic.UJtAlq14/`）：`/musl/cyclictest` 在启动期即因未实现 `sched_getscheduler(120)`、`sched_getparam(121)` 报 `unable to get scheduler parameters` 并 `Exited(1)`（`unsupported=[236, 120, 121]`）。
- **实现入口**：
  - [syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 与 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)：接入 `sched_setparam(118)`、`sched_setscheduler(119)`、`sched_getscheduler(120)`、`sched_getparam(121)`、`sched_setaffinity(122)`、`sched_get_priority_max(125)`、`sched_get_priority_min(126)`、`mlock(228)`、`munlock(229)`、`mlockall(230)`、`munlockall(231)` 及真实按 `sched_priority` 优先的轮转调度。[设计](../design/rt-sched-socketpair.md)
  - [socket_io.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/socket_io.rs)：接入 `AF_UNIX` `SOCK_STREAM` `socketpair(199)`，复用既有双向流端点、`open_pair_limited` 与回滚路径。
  - [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh)：新增 `test_sched_rt_mlock_and_socketpair`（`SCHED RT MLOCK AND UNIX SOCKETPAIR OK`）。
  - [cyclictest-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/cyclictest-probe.sh) 与 [remote.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/remote.sh)：新增 `cyclictest-baseline` 远端任务，实测官方 `cyclictest_testcode.sh`。

## 已执行验证

- **本地 RV64 复测**（`logs/phase3c-cyclic-retest.MHvkklTn/`）：`/musl/cyclictest -a -i 1000 -t1 -p99 -D 1s -q` 与 `-t8` 均输出真实微秒延迟直方图（`Min: 19 us, Avg: 40 us`）并 `exited=0`，帧与根堆均平衡。
- **本地门禁**（`logs/phase3c-local.log`）：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（`338 passed; 0 failed`、双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy `-D warnings` 与 29 项 Python 脚本回归全部通过。

## 冻结归档

远端容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，原盘复用 `run.OUXVQt2c` 压缩资产，guest `1 GiB`、单核、只读。三轮严格串行运行共享同一未提交源码归档 SHA-256：`5232f7adb8e1600633c7ccf585abb71064bd6c5f69ed943e9a71e5b4779d13f0`（基于 `ed1c7eb`）。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.ZK4gieqr` | `bash scripts/remote.sh pthread-check` | `Status: 0`，338 项宿主单测、双架构 `SCHED RT MLOCK AND UNIX SOCKETPAIR OK` 及全部核心探针通过 |
| `run.8ASVkBSu` | `bash scripts/remote.sh cyclictest-baseline run.OUXVQt2c` | `Status: 0`，原盘只读哈希一致、帧与根堆平衡；逐组实测明细见下表 |
| `run.X2SzTJ6V` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0`，双架构各 8 组默认入口与资源回收全部通过 |

三轮恢复的默认内核逐字节一致：
- `kernel-rv`：`9e20f6af24c68ed2de68595c3929149e984f4bf5c247c141d0a83a28687c0c71`
- `kernel-la`：`159ba299fdf414320b274a2d9480e89bc548a2d5a9093ebf17065912069fd868`

### `run.8ASVkBSu` 原盘 `cyclictest_testcode.sh` 四组实测明细

串口位于 `logs/remote/run.8ASVkBSu/logs/cyclictest-riscv64.Ve9yPX8U/` 与 `logs/remote/run.8ASVkBSu/logs/cyclictest-loongarch64.h5bSv5VC/`：

| 组合 | `NO_STRESS_P1` / `P8` | `STRESS_P1` / `P8` | `unsupported` | 关键观测 |
| --- | --- | --- | --- | --- |
| RV64 / musl | `success` / `success`（`Avg: 34 us`） | `success` / `success` | `[236×4]`（`get_mempolicy`） | `hackbench` 尝试创建 400 进程触达 `MAX_LIVE_PROCESSES=64`（`capacity=1`）提前退出，残留 1 个 `poll` 孤儿至 120s 超时 |
| RV64 / glibc | `success` / `success`（`Avg: 34 us`） | `success` / `success` | `[236×4]`（`get_mempolicy`） | 同上，四项 `cyclictest` 均 `success`，帧与根堆均 `balanced=true` |
| LA64 / glibc | `success` / `success`（`Avg: 45 us`） | `success` / `success` | `[236×4]`（`get_mempolicy`） | 同上，四项 `cyclictest` 均 `success`，帧与根堆均 `balanced=true` |
| LA64 / musl | `fail` / `fail` | `fail` / `fail` | `[236×4]`（未调用 `120`/`121`） | 该静态 musl 二进制在用户态直接返回 `ENOSYS`（上游 musl `sched_getparam` 存根行为），打印 `unable to get scheduler parameters` |

## 已知限制与后续工作

1. **`hackbench` 400 并发进程与孤儿进程**：`hackbench` 默认 10 组 × 40 任务 = 400 进程，超过当前 `MAX_LIVE_PROCESSES = 64` 槽上限；若需完整跑通 `hackbench` 压力并正常 `kill -2`，需评估 COW `fork` 与扩展进程槽上限（同时在脚本中提供 `/bin` applet 绑定使 `sleep 1` 可执行）。
2. **LA64 `musl` 静态 `cyclictest`**：实测该原盘二进制未发起 `120`/`121` 系统调用即在用户态报错，属于上游 musl 静态库限制，保持如实记录。
3. 本阶段结果为离线原盘观测，不替代比赛平台得分；Phase 3b 与 Phase 3c 代码均保留为基于 `ed1c7eb` 的未提交增量，待用户审阅授权。
