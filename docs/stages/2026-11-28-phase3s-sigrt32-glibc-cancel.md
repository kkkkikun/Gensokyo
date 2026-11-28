# 2026-11-28 Phase 3s 线程定向信号 32（glibc `SIGCANCEL`）与 glibc `libctest` 取消路径

## 问题与目标

Phase 3r（`run.1aYNPpbr`）将四组 `libctest` 的未支持系统调用清零后，串口显示双架构 glibc 静态 `pthread_cancel`、`pthread_cancel_points` 与 RV64 `pthread_cancel_sem_wait` 均报 `pthread_cancel(td) failed: Operation not supported`：glibc 使用信号 32（`__SIGRTMIN`）作为内部取消信号 `SIGCANCEL`，而内核此前仅开放 musl 使用的信号 33（`SIGRT_33`），对 `tkill`/`tgkill` 投递 32 号信号返回 `-EOPNOTSUPP`。

本阶段同步核查了其余两项代表性失败：
- 动态 `pthread_cancel` / `pthread_cancel_points` / `pthread_exit_cancel` 报 `libgcc_s.so.1 must be installed for pthread_cancel to work`，只读检查确认两张原盘 `/glibc/lib` 均不含 `libgcc_s.so.1`。
- `setvbuf_unget` 在本地 RV64 `syscall-audit-detail` 3 秒定向试跑中，仅 21 次上下文恢复后停在 `state=ready`（纯用户态自旋，无未支持或阻塞系统调用），属于 glibc 与 musl `libc-test` 行为差异。

目标：为线程定向实时信号 32（`SIGRT_32`）接入与 `SIGRT_33` 对称的有界 FIFO、信号帧与 `EINTR` 中断路径，补齐宿主单测与双架构探针，并完成同归档三连串行服务器验收。

## 设计与实现

- **信号队列与投递**：[signal.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/signal.rs) 新增 `pub const SIGRT_32: u8 = 32`，纳入 `DEFAULT_FATAL` 与 `CAUGHT_SIGNALS`，在 `ThreadSignals` 中为信号 32 与 33 各自维护独立的 8 槽有界 FIFO（`RT_QUEUE_CAPACITY = 8`，满返回 `-EAGAIN`），沿用既有 `SI_TKILL` 编码、屏蔽保留、单次消费及处置重置清理规则。
- **系统调用入口**：[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 在 `tkill`/`tgkill` 放行 `SIGRT_32`，双架构 RV64/LA64 共用同一投递与 `rt_sigreturn` 路径。
- **测试覆盖**：[signal.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/signal.rs) 将原 `realtime_33_*` 单测扩展为 `realtime_32_and_33_preserve_sender_fifo_mask_and_capacity`（宿主单测 342 项）；[pthread_clone.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/pthread_clone.c) 与 [pthread-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/pthread-probe.sh) 泛化定向实时信号探针，同时验证信号 32 与 33 的屏蔽入队、取消屏蔽 FIFO 交付与停驻 futex `EINTR`（输出 `DIRECTED RT32 SI_TKILL FIFO AND FUTEX EINTR OK` 与 `DIRECTED RT33 SI_TKILL FIFO AND FUTEX EINTR OK`）。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。以下三项运行使用同一未提交源码归档（基线 `9b82eb3`，归档 SHA-256 `c974175be2c4f07451cbfffa5aa80eca71098107c03c8e58a3f086cb185456e9`），三轮默认产物 `kernel-rv`（`aca2883434188b2a1e4a7c0e88b65694caa7795ba96e0a3f3acfd9a1de8f471a`）与 `kernel-la`（`543f01e6afea274cbbedf74286923afdd7275c68978f60d0bf7cbf9a193253b1`）逐字节一致：

- `run.roP6EMRO`（`pthread-check`，`Status: 0`，`Evidence fetch status: 0`）：342 项宿主单测、双架构默认与 `contest` Clippy、全套双架构定向探针全通过；RV64 与 LA64 `pthread-probe` 均输出 `DIRECTED RT32 SI_TKILL FIFO AND FUTEX EINTR OK`。本地另通过 29 项 Python 回归与 `bash -n`。
- `run.vz365QtY`（`libctest-cases run.OUXVQt2c`，`Task status: 1`，`Evidence fetch status: 0`）：四组均 `unsupported syscalls count=0`；RV64/LA64 musl 维持 217/217（107+110）；RV64 glibc 由 177/217 提升至 **179/217**（静态 87→89/107，动态 90/110，QEMU 耗时 51 s→45 s），LA64 glibc 由 178/217 提升至 **179/217**（静态 88→89/107，动态 90/110，QEMU 耗时 57 s→52 s）。静态 `pthread_cancel` 与 `pthread_cancel_sem_wait` 在双架构均通过，`pthread_cancel_points` 全部 7 处 `Operation not supported` 消除（仅剩非阻塞 `pthread_join` 取消点语义差异）。
- `run.pSKZk5j9`（`default-entry-check run.OUXVQt2c`，`Status: 0`，`Evidence fetch status: 0`）：双架构默认 14 组全部通过（RV64 181 s），帧与根堆均 `balanced=true`。本地已执行 `make all` 重建默认 `kernel-rv`/`kernel-la`。

## 限制与后续

- 当前仅开放线程定向实时信号 32 与 33，其余实时信号（34–64）与进程定向实时信号暂保持 `-EOPNOTSUPP`。
- 双架构 glibc `libctest` 剩余 38 项失败（静态 18 + 动态 20）均已归类：动态 3 项取消用例受原盘缺少 `libgcc_s.so.1` 限制，其余主要为 glibc 与 musl `libc-test` 的 locale/UTF-8/stdio/regex/`daemon`/`pthread_join` 语义差异，未发现新的内核系统调用缺口。
- 后续可排查原盘包装脚本 `libctest_testcode.sh` 在 RV64 与 LA64 musl 无法直接执行无 shebang `./run-static.sh` 的 BusyBox/内核交互，或评估将已稳定的额外套件（如 `libctest` musl 或 `UnixBench` 代表项）纳入默认启动计划；也可按用户授权审阅拆分 Phase 3q–3s 提交。未运行官网评测，未执行 Git 暂存或提交。
