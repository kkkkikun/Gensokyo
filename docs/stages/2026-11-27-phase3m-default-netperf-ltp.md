# 2026-11-27 Phase 3m 默认 Netperf 与 LTP 扩容

## 默认入口与约束

默认 `make all` 构建 RV64 与 LA64 时，分别嵌入 `config/boot-plan.conf` 和 `config/boot-plan-la.conf`。两份计划保留前八组，将每个 LTP 组从 8 个 ELF 扩至 12 个，追加 `lseek01`、`preadv01`、`pwritev01`、`preadv202`。这四项在原 LA 定向小批已有正向 Summary 和零未支持调用的记录。[定位向量小批](2026-11-25-vector-v2.md)

最后两组通过各自 libc 的 BusyBox 解释原盘 `netperf_testcode.sh`，原脚本负责协议标记与 loopback `netserver` 生命周期。显式绑定仅在组内生效。RV64 额外暴露原盘 musl 的 soft-float 解释器别名。LA64 为 Netperf glibc 组把 `/usr` 与 `/usr/lib64` 分别绑定到 `/glibc`、`/glibc/lib`，以保留其他组的命名空间。首轮双架构串口分别复现 `./netperf: not found` 和 `libm.so.6` 找不到，回执在 `logs/remote/run.RXhXQ1kP/`。只读提取的原 ELF 头确认 RV64 musl 的 `PT_INTERP` 为 `/lib/ld-musl-riscv64-sf.so.1`，LA64 glibc 的 `DT_NEEDED` 包含 `libm.so.6`，LA 原盘没有 `/usr`。

解析器仍在打开设备前校验整份计划，保持借用配置的固定容量数组，无新增堆分配。上限为 4096 字节、10 组、每个 LTP 组 12 个名称、每组 8 个合并绑定。两个 Netperf 组各有 20 秒预算，每个 LTP ELF 保持 15 秒，各命令的预算由现有单调计时路径执行。配置行预算合计 440 秒，目录组和 LTP 实际按 ELF 分别计时，整次测试的宿主超时为每架构 450 秒。iperf3 的原脚本在完成后仍需按预算收尾，完整 lmbench 的当前组预算为 240 秒，这一轮继续从独立门禁运行它们。

`scripts/check-default-entry.py` 校验 10 组严格顺序、每架构 96 个 ELF 执行记录，要求新增 LTP 每项都有正向 Summary、无失败或 broken，Netperf 按原脚本顺序完整输出五条成功结果。每个 Netperf 组同时要求外层命令退出 0、未支持调用为 0。已有 Basic、LTP、BusyBox、Lua 与资源回收判定保留。

## NOFILE 夹具与双架构探针

修正 RV64 ABI 夹具对 `RLIMIT_NOFILE` 的默认、上限及不变更新预期，对应 Phase 3i 已实现的 256 上限。将 `nofile` 和 `pipe` 原有 C 探针接入 LA64 原生 LP64S 构建，RV64 使用 `ecall`，LA64 使用 `syscall 0`。同一套用例、原有检查器和只读自编盘保留。两个脚本接受架构参数，缺省仍使用 RV64。服务器 `pthread-check` 串联双架构 fd、nofile、pipe，LA64 原生 C 夹具现已全部执行，含先前通过的 `proc-stat` 第四字 `pselect6`。

## 实测证据

最终源码为未提交工作树，基线 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，冻结归档 SHA-256 `2169caefb1662a4e0c919295e213aa16756496adf61f6b8f1910dcfee7bbbf1a`。临时限核 runner 和本地命令日志在 `logs/phase3m-server.RlFZ8aFq/`。容器固定为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，16 逻辑 CPU 配额及亲和性，Rust `nightly-2025-05-20`，QEMU 10.0.2。服务器 stdin 使用 `/dev/null`，以下三项串行，任务和取回状态均为 0。

- `run.jUDFCUKC`，`pthread-check`。341 项宿主测试、双架构默认及 contest Clippy、RV64 ABI，以及双架构 pthread、proc-stat、wait-rusage、msync、fd、nofile、pipe 均通过。
- `run.pqz1u1wf`，`default-entry-check run.OUXVQt2c`。复用 pre-20250615 两份原盘，压缩盘和来宾块盘只读，原盘前后 SHA-256 一致。RV64、LA64 各 10 组，根帧和堆均平衡。四个 LTP 组各从 113 增至 131 TPASS，每组新增四项分别贡献 4、3、3、8，失败、broken、跳过和警告均为 0。四个 Netperf 组各 5/5，共 20/20。BusyBox 与 Lua 保持各 53/53、9/9。
- `run.fRpb467I`，`contest-boot`。同一源码归档加服务器历史 `run.hfFyntK6` 中的原上游 Basic 源码。最小盘双架构各两组，原检查器通过，空盘和无盘正常关机。此前 `run.MiPYr319` 因临时快照缺该独立资产在编译前退出 2，失败日志已取回。

本地 `make check` 341 项、29 项 Python 回归、`make all` 和 `git diff --check` 通过。重放最终两份原盘串口，并以本地已有的上游 Basic 检查器分别确认四组均为 30/32，保留 `mount`、`umount` 失败。修改一份串口内存副本使新增 `lseek01` 的 TPASS 为 0，检查器拒绝该结果。重放摘要、编译命令和新旧默认内核指纹均在本地批次目录，工作树根目录已重建当前默认产物。三次服务器运行的双架构默认产物各自逐字节一致，回执和日志在 `logs/remote/<run_id>/`。本阶段未运行官网评测。
