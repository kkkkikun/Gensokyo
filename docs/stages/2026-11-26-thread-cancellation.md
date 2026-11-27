# 2026-11-26 Phase 2i 线程取消与 `/dev/shm`

以 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 和 Phase 2h 未提交工作树为基础，跟踪原盘线程取消失败，修复内核的投递、阻塞续体和后续文件创建缺口。入口、作用域、所有权与双架构差异见 [设计](../design/thread-cancellation.md)。

## 原盘定位与复测

本地 RV64 QEMU 6.2.0、单核、1 GiB、只读官方原盘。三组定向运行各用 5 秒预算直接执行 `/musl/entry-static.exe` 的 `pthread_cancel_points`、`pthread_cancel` 与 `pthread_cancel_sem_wait`。隔离目录包含临时跟踪源码、启动配置、摘要和串口。

| 本地证据目录 | 内核及观察 |
| --- | --- |
| `logs/phase2i-cancel-trace.4rug2253` | Phase 2h 代码；内核 SHA-256 `4692e5eff17aa2b0f9abf8073236694bfe3f80417a9327a1e233a4e750a01e33`。原盘 `rt_sigaction(33)` 注册成功，多个 `tkill(tid,33)` 均返回 `-95`。三例表现为失败、超时、失败 |
| `logs/phase2i-cancel-check.icrsxjpq` | 支持定向信号 33 之后；内核 SHA-256 `afc57505a7a9d222aa95ed30769b9e0c9f1fb5ad6260eeb89dfb66c416b55a50`。三例的投递返回 0，后两例退出 0，第一例只剩 `shm_open` 场景失败 |
| `logs/phase2i-shm-trace.02462rhm` | 在信号 33 修复后另跟踪启动调用，静态用例在最后一个场景确实调用 `openat("/dev/shm/testshm", 0xa8842)`，仍报告线程被取消。该本机动态直启因 QEMU 6.2.0 的启动熵缺口被拒绝 |
| `logs/phase2i-shm-check.x80a6yft` | 再补齐可写根目录下 `/dev/shm`；内核 SHA-256 `a27713c6a1621f2fa1a0ef7f528f0a441c6054555e3838547dfbfd7f49d838cf`。静态三例均退出 0 |

原盘 RV64 动态 musl `libc.so` SHA-256 为 `a174c80743882436816923d3afd8ca4a69ca92a89c88332ac95334052e2698bf`，其 `shm_open` 反汇编确实在 `open` 前设置取消禁用，并在返回前恢复。原盘静态 ELF 已剥离符号。反汇编和只读提取物保留在 `logs/phase2i-musl-abi.f6tmev84/`；对静态用例的内核层结论基于实际调用跟踪与目录修复后的复现。

## 门禁与最终归档

`pthread_clone.c` 直接验证 `tkill`、`tgkill` 的定向信号 33、`SI_TKILL`、发送者身份、屏蔽后保留两次待决投递，以及停驻 futex 的 `EINTR`。宿主单测精确检验 FIFO 顺序和满队列的 `EAGAIN`。`proc-stat.c` 验证 `/dev/shm` 创建、截断、`MAP_SHARED` 和 unlink 后租约存活。本地 `make check` 336 项通过，双架构 `contest` Clippy 与 29 项脚本回归通过。

远端容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，原盘 pre-20250615 复用 `run.OUXVQt2c` 压缩资产。guest 1 GiB 单核且盘只读。原始状态、配置和日志位于 `logs/remote/<run>/run.txt`、`task.log` 和该轮 `logs/`。

`run.8RMHGN9t` 和 `run.KIQ6NxY5` 是信号已修、共享目录尚缺的中间归档 `fc8ffb7c4bf560c958a3e4df4aa530cb60d92d2af15ae3a3a2ebd23ebf706d02`。门禁和原盘观测任务均成功，两架构原盘各 212/217，较上轮各增加 `pthread_cancel` 静态/动态与 `pthread_cancel_sem_wait` 静态三项，`pthread_cancel_points` 的共享文件场景仍失败。

最终包含 `/dev/shm` 的未提交源码归档 SHA-256 为 `f02af798739c6017e2f2965ba9170f4995c3a5a34952c2034f344fbcef9cabda`。本地顺序等待脚本先达到等待上限，核对默认门禁状态 0 后继续串行执行后两轮。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.35sWneDq` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组默认入口和资源回收通过 |
| `run.w9zzlFwi` | `bash scripts/remote.sh pthread-check` | 状态 0，336 项宿主单测、双架构 RT33、`/dev/shm` 及核心探针通过 |
| `run.prO9cFhk` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，两架构各静态 106/107、动态 108/110，共 214/217；原盘哈希一致，正常关机，根堆和物理帧回收平衡 |

最终定向串口在 `logs/remote/run.w9zzlFwi/logs/pthread-probe.4CBmZbWQ/` 和 `logs/remote/run.w9zzlFwi/logs/proc-stat.LLsQaQrR/`，两架构均有 `DIRECTED RT33 SI_TKILL FIFO AND FUTEX EINTR OK` 与 `DEV SHM CREATE MAP UNLINK OK`。

最终三轮归档一致，任务及证据取回状态均为 0，恢复的默认内核跨三轮逐字节相同。

- RV64 `9b1627d4e3f25b8e46bd23f4fb78c3c56dc4ae6bf9d084caa4509c0851092efe`
- LA64 `6d701470b084174e0587d2e14b41c1402072e14dfa4cab4526200bc7153be90a`

与 Phase 2h 的 `run.PB03aI70` 逐项对照，两架构各新增五项通过。分别为 `pthread_cancel` 和 `pthread_cancel_points` 的静态及动态入口，以及静态 `pthread_cancel_sem_wait`。其余 212 项结果一致，runner 等待错误仍为 0。最终原盘串口见 `logs/remote/run.prO9cFhk/logs/libctest-riscv64.pUpUvNFb/musl.serial.log` 与 `logs/remote/run.prO9cFhk/logs/libctest-loongarch64.UJifczFX/musl.serial.log`。

两架构均剩静态、动态 `socket` 和动态 `tls_get_new_dtv`。下一轮优先对 TLS 用例做定向跟踪，核对 `membarrier(283)` 与动态 TLS 等待行为的关联。本轮结论来自只读原盘离线测试，官网分数未重测。
