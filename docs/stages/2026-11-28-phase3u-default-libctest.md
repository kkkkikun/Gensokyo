# 2026-11-28 Phase 3u 默认启动接入 `libctest`（双架构各 16 组）

## 问题与目标

Phase 3r–3t 已先后完成私有匿名 `mremap(216)`、线程定向信号 32（`SIGRT_32`）以及 `execve` 对 `/proc/self/exe` 的解析，使四组 `libctest` 全部达到 `unsupported syscalls count=0`，且 RV64 musl/glibc 与 LA64 glibc 可直接通过原盘 `libctest_testcode.sh` 包装脚本运行。对于 LA64 musl 原盘 `/musl/busybox sh` 在 `-ENOEXEC` 后不重试回退的问题，本地实测确认改用同盘 `/glibc/busybox sh` 解释未修改的 `/musl/libctest_testcode.sh` 可完整跑通 217/217 且保持 `exited=0`、`unsupported=0` 与帧/堆平衡。

目标：将 `libctest-musl` 与 `libctest-glibc` 纳入双架构默认启动计划（每架构由 14 组扩至 16 组），在 `scripts/check-default-entry.py` 补齐逐例 START/END 与通过数断言及反例验证，并完成同归档三连串行服务器验收（原盘 16 组、最小盘/空盘/无盘、全套定向探针）。

## 设计与实现

- **启动计划上限与配置**：
  - [boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)：`MAX_GROUPS` 由 14 增至 16（组存储已在 Phase 3n 迁至堆 `Vec`，不增加启动栈占用）；同步更新默认计划预算单测（总预算由 `710` 增至 `920`）。
  - [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf)：新增 `libctest-musl`（90 s，`/musl/busybox sh /musl/libctest_testcode.sh`）与 `libctest-glibc`（120 s，`/glibc/busybox sh /glibc/libctest_testcode.sh`）及组作用域 `/bin`、`/bin/sh` 绑定。
  - [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)：新增 `libctest-musl`（90 s，以同盘 `/glibc/busybox sh` 解释未修改的 `/musl/libctest_testcode.sh`，附 `/bin`、`/bin/sh`、`/usr`、`/usr/lib64` 绑定）与 `libctest-glibc`（120 s，`/glibc/busybox sh /glibc/libctest_testcode.sh` 及同组绑定）。
- **默认入口检查器**：
  - [check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py)：将 `libctest-musl`/`libctest-glibc` 加入 `EXPECTED_GROUPS`，新增 `check_libctest_group` 校验解释器路径、`unsupported_calls == [0, 0, 0]`、`exited=0`、END 边界后退出、107 静态 + 110 动态成对用例边界与精确通过数（musl 217/217，glibc 179/217）；本地另以反例验证缺例、少过或错误 shell 路径均被拒绝。
  - [default-entry-check.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/default-entry-check.sh)：宿主机单架构 QEMU 超时预算由 450 s 放宽至 540 s。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。以下三项运行使用同一未提交源码归档（基线 `9b82eb3`，归档 SHA-256 `a831d56c1179bb144f7bbace87da2ecec7be30cf566052124e809de67b7c7bdf`），三轮默认产物 `kernel-rv`（`de6d4a9e647c097a9b4a87dfc8d01580d5139bd2a73eed018d2a1a30c62035bb`）与 `kernel-la`（`36c5ce208769f73949d90eea61f6586dad1ff61fb8d9e297ec633f9ff4e4ff4d`）逐字节一致：

- `run.BmJLRq4F`（`default-entry-check run.OUXVQt2c`，`Status: 0`，`Evidence fetch status: 0`）：双架构默认 16 组（每架构 102 次顶层 ELF 执行）全部通过，帧与根堆均 `balanced=true`：
  - **RV64**：整次 QEMU 用时 **245 s**；`libctest-musl` **217/217**（107+110）、`libctest-glibc` **179/217**（89+90），四组 `unsupported=0`；既有 Basic（离线 30/32×2）、LTP（131 TPASS×2）、BusyBox（53/53×2）、Lua（9/9×2）、Netperf（5/5×2）、iperf3（6/6×2）、libc-bench（27/27×2）零回归。
  - **LA64**：整次 QEMU 用时 **247 s**；`libctest-musl` **217/217**（107+110）、`libctest-glibc` **179/217**（89+90），四组 `unsupported=0`；既有 14 组零回归。
- `run.0chuvBaO`（`contest-check`，`Status: 0`，`Evidence fetch status: 0`）：343 项宿主单测、双架构 Clippy、最小盘/空盘/无盘启动退化全部通过。
- `run.QkPyIPqH`（`pthread-check`，`Status: 0`，`Evidence fetch status: 0`）：343 项宿主单测、双架构默认/`contest` Clippy 与全套双架构原生探针全部通过；本地另通过 29 项 Python 回归与 `check_libctest_group` 正反例测试。本地已执行 `make all` 重建默认 `kernel-rv`/`kernel-la`。

## 限制与后续

- 离线检查器通过不等于官网评测得分；Basic 离线裁定仍保留 `mount`/`umount`（各 30/32），glibc `libctest` 保留 38 项上游库/原盘差异（含动态缺 `libgcc_s.so.1` 与 locale/stdio/regex 差异）。
- 当前默认单架构整次启动约 245–247 s。下一步可由用户审阅并授权拆分提交 Phase 3q–3u，或进一步评估剩余套件（如 `UnixBench`、`cyclictest`、`lmbench`）与官网评测总时长预算的取舍。未运行官网评测，未执行 Git 暂存或提交。
