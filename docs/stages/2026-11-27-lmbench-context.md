# 2026-11-27 Phase 3h lmbench 上下文切换校准与独立门禁

## 目标与设计

Phase 3g 的 RV64 musl 两进程 `lat_ctx` 在第一个 fork 之前触发 20 秒预算，临时跳过 `l_overhead` 后通过。本轮核对看门狗现场和真实计时样本，用完整自动校准建立可重复的双架构独立门禁。

`scripts/lmbench-probe.sh` 新增 `context` 模式。运行原盘 ELF 的 `lat_ctx -P 1 -N 1 -s 32 2 4 8 16 24 32`，每个 libc 单独启动，组预算 120 秒、QEMU 外层预算 145 秒。子集覆盖到 32 进程，给现有描述符和进程容量留出空间，保持 Phase 3g 的短预算观察与原整套脚本入口。正式测量保留原程序自动校准，来宾未设置 `ENOUGH`、`LOOP_O` 或 `TIMING_O`。

门禁要求同一次真实启动中按顺序得到六个正数时延、程序退出 0、未知系统调用为 0、无剩余进程、帧与根堆平衡、正常关机，原盘哈希前后一致。`scripts/remote.sh` 新增 `lmbench-context`，可在后续验收中复用原压缩资产。本轮代码改动限脚本，诊断内核只保留在忽略目录。RV64 和 LA64 继续用各自现有用户 ABI、启动和时基，门禁逻辑共用。

## 校准对照

- 只读提取 RV64 musl 原 ELF 后，反汇编确认 `init_timing` 依次尝试 5、10、50、100 ms 的校准目标，有 1 s 回退分支。带 PC 和寄存器记录的 20 秒实验在 `l_overhead` 的指针追逐循环中到期，保存的 `s2` 解码为 1,000,000 µs，当时没有子进程。同一原 ELF 的相同两进程命令在独立 90 秒预算内输出 `158.13 µs`、退出 0，回收三个子进程。
- 首次把采样挂在内核 `gettimeofday(169)` 时没有样本。原 ELF 反汇编表明，这版 musl 的 `gettimeofday` 通过 `clock_gettime(CLOCK_REALTIME)` 取得时刻。改在 `clock_query` 记录后再次复现 20 秒超时，捕获 `0x6f7a8`、校准目标 1,000,000 µs，循环剩余 135,919,854 次，子进程仍为 0。
- 此次采样取得 389 个 realtime 读数，未出现逆序，最长相邻间隔 1,114,678 µs，其中 11 次落在 0.95–1.2 s。以同一硬件计数器计算间隔，采样内差值最大 145.70 µs。此样本支持 RV64 musl 的短预算耗尽在长目标校准。采样范围无法判定所有平台的时钟行为或 64/96 进程的完整脚本行为。

## 验证与复现

基线为 `a9d6fca` 加 Phase 3f/3g 未提交内核与本轮 Phase 3h 脚本。原盘来自 pre-20250615，哈希与 `run.5tYIHLNk` 一致。本地 Rust `nightly-2025-05-20`、QEMU `9.2.1`，单 hart、1 GiB，使用 `QEMU_CONTEST_DEVICES=0` 适配本机缺少 slirp 的 QEMU。原盘以只读方式挂载。相同条件可用 `QEMU_CONTEST_DEVICES=0 bash scripts/lmbench-probe.sh <arch> <只读原盘> context </dev/null` 重跑。

| 架构与 libc | 2 | 4 | 8 | 16 | 24 | 32 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| RV64 musl | 116.60 | 153.63 | 177.46 | 278.86 | 333.74 | 426.23 |
| RV64 glibc | 105.77 | 135.92 | 171.94 | 257.38 | 345.41 | 433.46 |
| LA64 musl | 135.04 | 151.95 | 230.45 | 317.74 | 421.69 | 506.59 |
| LA64 glibc | 147.76 | 176.43 | 225.95 | 340.82 | 405.83 | 484.23 |

上表为本地 QEMU 实测（µs）。双架构各两组均退出 0，合计 24 条测量行。只读原盘前后 SHA-256 一致、两架构根堆和帧释放通过。运行证据在 `logs/phase3h-context-local.NQAfzkCG/logs/lmbench-{riscv64.9Wwz3xRm,loongarch64.Ttzzk8YB}/{musl,glibc}.serial.log`，同目录有每组 boot plan、产物和原盘摘要。运行源文件摘要在 `logs/phase3h-context-source.sha256`，工具版本在 `logs/phase3h-context-versions.log`。

脚本语法与 29 项 Python 脚本回归通过。QEMU 快照完成后收紧检查器的物理行匹配及剩余进程检查，使用四份原始串口重放均通过，并确认断开的测量行被拒绝，证据为 `logs/phase3h-context-checker-replay.log`。来宾参数和内核源码保持与运行快照一致。校准对照的 `first.serial.log`、`serial.log`、`timing-summary.txt` 、原 ELF 反汇编 `elf-analysis.log` 以及探针源码均位于 `logs/phase3h-timing.2IP2qoTj/`。

## 后续边界

64/96 进程及完整 `lmbench_testcode.sh` 仍待验收。RV64 musl 原 ELF 的 `create_pipes` 对每个请求进程创建一对描述符，64/96 个管道仅数据端点就需要 128/192 个槽。当前每表 128 个槽，另有标准描述符和测量框架占用。下一轮可以先以真实 `pipe2` 失败与回收记录验证边界，再评估描述符和进程槽容量。当前数据只覆盖 2–32 进程的独立配置。

本轮未启动远端任务，现有远端授权与 Phase 3g 记录一致。之后若获得新快照上传授权，可用 `bash scripts/remote.sh lmbench-context run.OUXVQt2c </dev/null` 严格串行复用只读原盘。
