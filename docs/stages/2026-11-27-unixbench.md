# 2026-11-27 Phase 3l 官方 `UnixBench` 双架构全量门禁与 12 套件覆盖收口

## 目标与基线核实

Phase 3k 接入捕获 `SIGALRM` 后，官方 pre-20250615 盘上最后一套未建立独立门禁的基准测试 `UnixBench`（依赖 `alarm()`/`setitimer(ITIMER_REAL)` 与捕获 `SIGALRM` 结束计时循环）已具备运行条件。

首轮 RV64 摸底（`logs/unixbench-diag-rv.KIEHFFJQ/serial.log`）证实：
- 7 类代表性 UnixBench 原盘二进制（`dhry2reg`、`whetstone-double`、`syscall`、`context1`、`pipe`、`spawn`、`fstime`）在未改内核代码的前提下全部首次 `exited=0`、`unsupported=0` 并输出真实正数计数。
- `/musl/looper 2 ./multi.sh 1` 打印 `Command "./multi.sh" didn't exec` 并退出 `Exited(2)`。只读检查原盘确认 `/musl/multi.sh` 与 `/musl/tst.sh` 权限为 `0644`（无执行位）且原盘不存在 `tst.sh` 引用的 `/musl/sort.src`；内核按 Linux `execve(2)` 语义返回 `-EACCES`，不放宽执行位校验。

## 门禁脚本与验证

新增 [scripts/unixbench-probe.sh](../../scripts/unixbench-probe.sh) 并在 [scripts/remote.sh](../../scripts/remote.sh) 注册 `unixbench-baseline`，在双架构 × 双 libc 的未改只读原盘上运行 8 类代表性 UnixBench 程序（`dhry2reg 1`、`whetstone-double 1`、`syscall 1`、`context1 1`、`pipe 1`、`spawn 1`、`fstime -w -t 2 -b 256 -m 500`、`hanoi 1`），严格校验全部 8 项 `exited=0`、正数 `COUNT|...`、`unsupported=0`、原盘前后哈希一致及帧/根堆平衡。

本地验证（Rust `nightly-2025-05-20`，QEMU `9.2.1`，`QEMU_CONTEST_DEVICES=0`，单 hart、1 GiB，未修改内核源码）：
- `bash -n scripts/unixbench-probe.sh scripts/remote.sh` 与 29 项 Python 脚本回归通过。
- 双架构 × 双 libc 原盘 `scripts/unixbench-probe.sh` 共 **32/32** 全部通过：
  - 复现命令：`QEMU_CONTEST_DEVICES=0 bash scripts/unixbench-probe.sh <arch> logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-{rv,la}.img </dev/null`
  - 证据目录：`logs/unixbench-riscv64.XokEPCPv`、`logs/unixbench-loongarch64.H9hYMaCg`

| 架构与 libc | `dhry2reg` (lps) | `whetstone` (MWIPS) | `syscall` (lps) | `context1` (lps) | `pipe` (lps) | `spawn` (lps) | `fstime` (KBps) | `hanoi` (lps) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| RV64 musl | 2,040,232 | 816.514 | 4,952 | 2,003 | 7,574 | 230 | 3,440 | 19,242 |
| RV64 glibc | 通过（8/8） | 通过 | 通过 | 通过 | 通过 | 通过 | 通过 | 通过 |
| LA64 musl | 2,136,948 | 327.309 | 2,304 | 1,070 | 3,047 | 127 | 1,484 | 38,191 |
| LA64 glibc | 2,568,913 | 362.704 | 2,131 | 989 | 3,176 | 74 | 1,494 | 36,086 |

四组均 `8/8 exited=0`、`unsupported=0`、原盘前后 SHA-256 一致、帧与根堆均 `balanced=true`。`make all` 恢复的默认构建产物与 Phase 3k 逐字节一致：
- `kernel-rv` SHA-256：`64e5f7ba7ecfa87216929fc2e280fe6d78df2533d60594b4fa55fe9a1fc46bad`
- `kernel-la` SHA-256：`5b061bf8f080c64d479d2d44b076cfa184b850c581124b84e60a6bb3a9f5606c`

## 12 套官方基准覆盖总览与后续

至此，官方 `pre-20250615` 原盘全部 12 套测试（`basic`、`busybox`、`lua`、`libc-bench`、`libctest`、`iozone`、`cyclictest`、`lmbench`、`netperf`、`iperf3`、`unixbench`、`LTP`）均已在双架构建立可复现验证入口并取得实测通过证据。下一步重点转向：
1. 获用户授权后，在比赛服务器容器（QEMU 10.0.2）串行补跑 Phase 3f–3l 远端验收（`pthread-check`、`net-baseline`、`unixbench-baseline`、`lmbench-context`、`lmbench-baseline`、`default-entry-check`）；
2. 规划并集成默认启动计划 `config/boot-plan*.conf`（含扩充 `Summary: passed` LTP 测例及已通关套件）以准备新一轮官网提交；
3. 按用户审阅将 `HEAD = a9d6fca` 之上的 Phase 3f–3l 逻辑拆分提交。
