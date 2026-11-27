# 2026-11-26 Phase 2g 普通 `FUTEX_REQUEUE`

在 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 和 Phase 2f 未提交增量上推进普通重排，目标是打通原盘 musl 条件变量。阶段 2f 定向串口记录了原盘的操作 131 和 3 均返回 `ENOSYS`。两架构复用同一实现，队列顺序、时间域、键代数和物理页所有权见 [普通 futex 重排设计](../design/futex-requeue.md)。

## 定向验收与修正

- `tests/user/proc-stat.c` 用跨进程共享文件映射验证两种负计数、未对齐和未映射目标、出错队列不变、同键大计数、唤醒与转移实际计数、目标 FIFO 及位集过滤。转移的 realtime 定时等待者保留原绝对截止，超时后无残留。对应夹具总计 33 个后代、34 个回收。
- `tests/user/pthread_clone.c` 验证私有重排移动一个线程，旧地址唤醒不到，且无标志唤醒找不到显式私有键。宿主单测验证有符号解码、地址空间代数与保留共享页的租约。最后一个用户地址空间释放后，租约继续持有该物理帧，丢弃租约后帧池归还到基线。
- 本地 `make check` 和双架构 `contest` Clippy `-D warnings` 通过，331 项基线加 2 项宿主回归共 333 项，29 项脚本回归通过。最终本地检查日志位于 `logs/phase2g-final-key-local.log`。
- 前序 `run.mXTAU2qT` 源归档 `979a1eae92ea1175de3dc8e0f8a37d1ea16fd9104d3e27a70f044599c143a4c7` 的双架构定向探针通过。随后构造跨进程重排到目标私有页并由目标进程执行同一 ELF 的反例。原内核 `run.mXTAU2qT/kernel-rv` 会让新映像唤醒旧等待者，夹具报 `stale destination key survived exec`、ELF 退出 99。加入映像代数后，同一 RV64 QEMU 6.2.0、1 GiB、单核、只读夹具中，新映像唤醒返回 0，等待者按原超时退出，ELF 退出 0。源码、盘摘要与两份串口在 `logs/phase2g-exec-key.g0n3dsel/` 的 `probe.c`、`inputs.sha256`、`preimage.serial.log`、`final.serial.log`。
- 在 `logs/phase2g-cond-check.v_isipk0/source` 的隔离源码中，用 6 秒预算分别直跑未修改原盘的 `/musl/entry-static.exe pthread_cond` 和 `pthread_cond_smasher`。早期重排内核（映像代数修正前）在同一 RV64 原盘及 QEMU 6.2.0 下两例均退出 0。配置、局部源码摘要、内核 SHA 和串口由该目录的 `source/config/boot-plan.conf`、`inputs.sha256`、`kernel.sha256`、`serial.log` 留档。最终归档再跑全量原盘。

## 最终源码归档与原盘

远端使用 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。原盘为 pre-20250615，复用 `run.OUXVQt2c` 压缩资产，guest 为单核、1 GiB、只读。最终源码未提交，归档 SHA-256 为 `c44fdecd3b052ee2aab20b11a37240e829f1b91eb81472106c5c5e5bab23ec3e`。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.yUiN5qrn` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，两架构各静态 101/107、动态 104/110，共 205/217；原盘哈希未变，正常关机，堆与帧回收平衡 |
| `run.AwrAXmzw` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组默认入口和资源回收通过 |
| `run.EYLyYquS` | `bash scripts/remote.sh pthread-check` | 状态 0，333 项宿主单测、双架构 Clippy、私有重排、共享重排和其余核心探针通过 |

三轮最终源码归档一致，任务和证据取回均为状态 0。恢复的默认内核跨三轮逐字节一致。最终双架构定向串口位于 `logs/remote/run.EYLyYquS/logs/pthread-probe.LfTN4Z97/` 和 `logs/remote/run.EYLyYquS/logs/proc-stat.h6AYfVpx/`。产物 SHA-256 如下。

- RV64 `45fec401ca7a4d5d1b735440bde2e7a4c7a32e24d26c8906f783b4c97faca4a9`
- LA64 `b92a9311987ba079c8a9631515d1cf080eb7e0d56665e364f60914290dd04cd8`

逐例比对阶段 2f 的 `run.q8E0ENqb`，RV64 与 LA64 各有四个结果从失败变为 `Pass!`，分别是两个条件变量用例的静态与动态入口。其余 213 项结果一致。runner 等待错误仍为 0。原盘日志见 `logs/remote/run.yUiN5qrn/logs/libctest-riscv64.8yR26zOC/musl.serial.log` 与 `logs/remote/run.yUiN5qrn/logs/libctest-loongarch64.4IsxY92d/musl.serial.log`。

下一轮优先给现有 `/dev` 命名空间接入 `/dev/null` 和 `/dev/zero` 的实际字符设备语义，再验证 `stat` 和 `syscall_sign_extend`。本轮结果来自只读原盘离线复测，官网分数未重测。
