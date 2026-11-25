# 2026-11-25 捕获 SIGINT、sigreturn 和休眠中断

承接[默认终止信号](2026-11-25-default-termination-signals.md)。LA 原 musl/glibc `clock_nanosleep01` 基线 `run.1MMrhfWP`，两边已越过 SIGTERM cleanup，libc 休眠没有按 SIGINT 中断，余量不合法，直接 syscall 变体触及 15 s 预算，各 6 TPASS、1 TFAIL、2 TCONF。旧失败、原始 ELF 和运行库均保留。

核对 Linux v6.12 两架构的 sigframe 和返回规则，实现[双架构用户信号帧](../design/caught-sigint.md)、私有 RX 返回页、带真实发送者的 SIGINT、139 和 115 的中断结果。恢复只允许本任务活动帧栈顶，先拷入并验证整帧、PC/SP 和标量 FP 扩展，再更新 mask/寄存器。特权状态由原始 RV U-mode / LA PLV3 入口决定。相对余量按硬件计时回写，绝对模式忽略 rem，坏地址按 EFAULT。现有等待继续共用同一停机与释放路径。

固定学校容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、断网，nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。按 WSL `scripts/remote.sh` 串行 `proc-stat-check`、`ltp-la-clock-sleep run.RDUEbjw6`、`ltp-la-wait4 run.RDUEbjw6`、`ltp-la-core run.RDUEbjw6`。时钟小批每项 15 s，另两组每项 5 s；原 LA 资产 `pre-20250615` SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。原盘 basic、全量 LTP 和平台不在本轮。

## 首轮验证和 musl 调度缺口

`run.77j1rDK7` 任务和取回均0，dirty 源码归档 SHA256 `c63f39830e1e6f58ca3d50dbe8252e36dd634a0a32a6012cc9f5c5c0c1a0549f`。298 条宿主测试、四组 Clippy、双架构探针和 wait-rusage、既有 exec/ABI 和默认双构建通过。本地编译 RV 用户探针和 29 个 Python 用例通过。

双架构串口 `logs/remote/run.77j1rDK7/logs/proc-stat.9BvCOQSh/{riscv64,loongarch64}/serial.log`。两边实测 handler 进入和返回、真实发送者、对齐、收取掩码、改写 FP 后恢复、相对 EINTR 和正剩余量、绝对 rem 未动、非法相对 rem EFAULT、返回页 mprotect 拒绝、无活动帧和篡改 PC 均 SIGSEGV。各 children12/reaped13、帧/namespace 堆平衡、unknown0。未专门测试嵌套深度边界或处理器内 fork 后再执行 sigreturn。

首轮默认内核 SHA256 RV `843597a05f9338fa2fec18ad34e5884b75e27d9939d52b864f3ee3f0ffe800c3`、LA `8dd567649901d882c6f0494924616ca0affd4931b90d402936f47dbf2359b3ba`。

首轮原时钟六项 `run.huWuCL2t`，源归档 `45f6f5751b2418a220bdf4f65c5d0f6fdc8caa77ac39908b7d420305858716f2`，任务和取回均0。glibc 01 已 12 TPASS、2 TCONF、exit0，原 02/04 四个样本通过。musl 01 在首个 SEND_SIGINT 未继续输出，后触发 watchdog syscall boundary，保留 3 TPASS、15 s 超时。六项资源平衡。串口 `logs/remote/run.huWuCL2t/logs/ltp-probe.elz9ZQ0a/serial.log` SHA256 `7900664a5dc0e34260f5d3a4a0d3f87382c56ae48e4a2b6d78e512ebd25e09be`。

musl 的实现把 `CLOCK_REALTIME`、flags=0 的休眠分流至 101，`usleep` 同样调用 `nanosleep`。旧 101 在 trap 内等待，信号用例中发送者和等待者无法及时交还单 hart。将 Family 内的 101 接到同一等待/恢复路径，保留裸架构探针独立等待。定向探针增加 raw 101 的相对 EINTR 与余量检查。musl 源码作为路径参考，实际原 ELF 与运行库仍按发布摘要核对。

## 最终定向回归

`run.GAwpCqZx` 任务和取回均0，dirty 归档 SHA256 `2cdab5f5536e5ec69c3247523812aac0adb632ac61837694002d713075ab41ba`。298 条宿主、四组 Clippy、扩充后的双架构定向与 wait-rusage、既有 exec/ABI 和默认双构建均通过。两架构都用 raw 101 触发 EINTR、验证有效余量，保留 115 的所有此前正反例。两边 children13/reaped14、unknown0、帧和 namespace 堆平衡。串口 `logs/remote/run.GAwpCqZx/logs/proc-stat.T9AtykUj/{riscv64,loongarch64}/serial.log`。

最终默认内核 SHA256 RV `7d629c21c7dbfa4deee80636f41b053f2ec14c850064016509e48f7ba25aa05f`、LA `77499e0f8d5a1782e305bc2cfd485290bb50d543d68d04b1bbeb9de314a0d90a`。

## 最终原始 LTP 小批

`run.k6diQ8om` 原时钟六项任务和取回均0，dirty 归档 `07837157c5a57011e90d077f8d9b7082e133da8e217c0d791f72384428e64c0c`。原 musl/glibc 01 各 12 TPASS、2 TCONF、exit0、unknown0。libc 两个坏指针用例按原逻辑跳过，对应直接 syscall 变体验证坏地址，包括被打断后相对余量地址 EFAULT。两套 02 各 7 TPASS、exit0，原辅助调用未知序列 musl `[167]`、glibc `[435,167,179]` 保留。两套 04 各 4 TPASS、exit0、unknown0。六项无 TFAIL/TBROK/超时，资源平衡。证据 `logs/remote/run.k6diQ8om/logs/ltp-probe.y03x1A1D/`，串口 SHA256 `c3985f07c88dfd68925b7b2f2874d8503bcb5498398175851e82b96a998eb0ae`，夹具前后均 `c1c5d938f3d60eb17975561800bf9a2de1d731a36d78be8569aeb51cd30d3487`。

`run.tETLbFCN` 原 wait4 串口 `logs/remote/run.tETLbFCN/logs/ltp-probe.6OJtcQFI/serial.log`，SHA256 `38dd08919adfa01a8cad87eb328c2335f4100a94ca0c0d54878a777044a1c1a3`，两套 401 各 3 TPASS，两套 402 各 1 TPASS，四项 exit0。两套 403 保留 tainted 缺失、TBROK/exit2。夹具前后 SHA256 均 `dc0817b01863244c2951cc733496ad8e64d1f77500889a81ca671df7dade33c7`。

`run.Gs3oX967` 原 core 六项全部 exit0，共 204 TPASS。串口 `logs/remote/run.Gs3oX967/logs/ltp-probe.kqYbSH31/serial.log` SHA256 `3555ba1916a15a93caf716fc2c2d37c6a885cf64a55a7b93218ee2bfc00ea327`，夹具前后 SHA256 均 `fc6825a1174a070ff35a046950a366e9a98332a164e3950bdfdcf253dda2a140`。

wait4/core 任务和取回均0、各项资源平衡且 unknown0，dirty 归档相同 `fc6774e9fcd4726246e36367836d5f6cde7373488c4b03c5a442f6493db3b5e4`。最终三批的原 ELF/运行库摘要、符号链接、选择清单及 boot-plan 各自与上轮一致。实际 LA probe 内核时钟组 `72b1e3301a8c1c68812f766c5e6899b4753b8f0582b3735ecd9b15e09b6ccab4`，另两组 `068aed4ebdad556716003e52308a4c6615f93e70b55e4efc5d00cb03c13ff286`。恢复默认二进制与最终定向构建一致。首轮 wait4/core `run.6Nq2s9jd` 和 `run.9afNWYc6` 先前结果均留存。原盘缺分区两项继续沿用历史结论。

## 提交草案

```text
feat(task): deliver caught SIGINT and resume interrupted sleep

Encode RV64 and LA64 user signal frames and restore validated user
state through an RX sigreturn trampoline. Make family nanosleep and
clock_nanosleep yield and deliver EINTR with the relative remainder.

Verify frame handling, scalar FP, masks, and sleep errors on both arches.
All six original LA clock cases exit 0. Both wait403 taint blockers
remain. The original core six exit 0 with 204 TPASS. Full LTP and
platform testing were not run. Other caught signals and altstack
remain outside this implementation.

AI assisted diagnosis, implementation, verification, and documentation.
```
