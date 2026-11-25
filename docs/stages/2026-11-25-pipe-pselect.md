# 2026-11-25 原 select 小批与 pselect6

承接[管道 ppoll](2026-11-25-pipe-ppoll.md)，用原 LA 发布盘的 select02/03/04 各两种 libc，覆盖真实时钟采样、错误输入和空/满管道结果位清除。select01 的命名 FIFO 不在本阶段。select02 原固定传 `nfds=1`，用于采样超时；真实管道数据与 EOF 另由定向探针验收。

## 基线

`run.qVlhdxwg` 任务、取回均0，dirty 归档 SHA256 `a51ef18216d5f99d84e115d5c8a3e0bd287af3185be762e13cb53ab4f2b96277`。两套 select02 均 exit33，分别在 libc 变体产生七条 ENOSYS 失败，直接 pselect6 产生一次 ENOSYS/TCONF。两套 select03 均 exit3，各记录 15 次 72；坏超时指针的 libc 包装层触发故障，由原测试记录为预期信号。两套 select04 均 exit33，各记录 3 次 72，对应两个 libc 断言和一次直接变体。72 是 asm-generic 的 pselect6，运行中的变体顺序、编号和参考 libc 的分流源码相互吻合。老 select、`_newselect` 和独立 time64 号由原套件保留 TCONF。串口 `logs/remote/run.qVlhdxwg/logs/ltp-probe.Hq4cJPlh/serial.log` SHA256 `4a835738ac70c19c5f1a550cc101cd7d0c66ff65b7c5833229587289b4a853fc`，六项资源平衡。

## 实现与验收入口

[设计](../design/pipe-pselect.md)记录 FD 集合快照、真实管道查询、返回计数、EBADF、掩码及 EINTR 的差异。无需为 select 添加另一套等待循环。select02 的两个有效计时变体各有 8.25 s 的原始请求，故此小批最终给 25 s，基线 15 s 下失败均已有实际退出。原 poll/ppoll 15 s 保持。原程序、库、参数、计时阈值不变。

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、断网，nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。串行 WSL `proc-stat-check`、`ltp-la-pipe-select run.RDUEbjw6`、`ltp-la-pipe-poll run.RDUEbjw6`。资产 LA `pre-20250615`，ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，压缩盘 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。

## 定向回归

`run.N8Srs11G` 任务和取回均0、dirty 归档 SHA256 `0b96e959df098d4449b39d0836fc27fd061c3e871c756707a3ecabd0245204b1`。298 宿主测试、四组 Clippy、两架构原生定向与 wait-rusage、原 exec/ABI、两个默认内核构建均通过。本地 29 个 Python 测试及裸 RV 探针链接通过。

两架构原生串口 `logs/remote/run.N8Srs11G/logs/proc-stat.vDOxrtc6/{riscv64,loongarch64}/serial.log`。验证第二个 FD 字、超出 nfds 的输入和无关字处理、一个 fd 同时读/写计为 2、关闭 fd 返回 EBADF、坏 FD 集/超时/掩码参数、真实定时清零、管道写入唤醒、EOF 可读且异常集合为空、EINTR 保留集合并恢复 mask。children20/reaped21、unknown0、帧和 namespace 堆平衡。默认 RV/LA SHA256 分别 `4828139491b1bef78c0c289cfc6aa42803152fcf7eb32220c5a1e3f3613647a5`、`cdec0ef47a4c2f49a28b055058e28bf6897b6e8c5fe7e6085ecd1497420fe983`。

## 原 select 复测

`run.GUnuyCwV` 的任务、取回均0，dirty 归档与定向相同。六项全 exit0、资源平衡、无 TFAIL/TBROK/超时或完整性问题，共 68 TPASS。02/03/04 在每个 libc 版本的 TPASS 分别为 14/16/4，覆盖 libc 及原生 72 两个变体。受平台 syscall 表限制的 select/_newselect/独立 time64 三种分支继续报告 TCONF，每套的 02/03/04 分别 3/24/3 条。两套 03/04 unknown0；02 还报告辅助调用，musl 为五次 167，glibc 为五次 435、五次 167、两次 179。没有 72 未支持记录。

证据 `logs/remote/run.GUnuyCwV/logs/ltp-probe.3fdy5iIY/`，串口 SHA256 `4af765f6a9ac6bec8fb0f6979a2995ceede1a589aeeccdfc9fd29e6c5ad842a9`，子集盘前后均 `5eb4db8a852eb4592210ac7a18ca727f43daa7040f94eca96c1020dd57f1d892`。实际 LA 探针内核 `3ee03176436cc1113a9443b4f8768cebc50530b509d10d66da31890e6803ee19`，恢复默认 RV/LA 与定向一致。程序数组、原 ELF/库指纹和符号链接与基线相同，25 s 的 boot-plan 变更见本阶段。

## 原 poll/ppoll 回归

`run.YzwegcDG` 六项都 exit0，共 58 TPASS。两套 poll01 各 2、poll02 各 7、ppoll01 各 20。poll02 保留辅助调用 167 与 glibc 另有 435/179，其他两对 unknown0。六项资源平衡，无 TFAIL/TBROK、超时或完整性问题。任务与取回均0，dirty 归档 `7991ecf52113cdded014a373374cc68519e5d6497b4f47a9c4c9dfd431f670ba`。

证据 `logs/remote/run.YzwegcDG/logs/ltp-probe.ucfZJMRi/`，串口 SHA256 `cb43adfe35bde77a09605ae0b9a5179879a48edb2f7ec1e82720d6240598fdd9`，盘前后均 `16bc416496017cba65f5645fc72154eb24ba0e8dee0628aa74fd43bdc33367a5`。实际探针内核 `1948e373c55f9aac4528e584cb0c02014ddf4e2752c37d85890936d386a013ec`。程序、库、符号链接和 15 s boot-plan 和上一轮一致，恢复默认 RV 与 LA 内核分别与定向及新小批一致。上轮 poll02 的中间计时失败日志继续保留。

本轮未运行 wait403、原盘 basic、全量 LTP 或平台，原 tainted 与原盘缺分区的 mount/umount 继续沿用既有结果。

## 提交草案

```text
feat(fs): implement native pselect6 readiness sets

Decode LP64 descriptor sets and the signal-mask argument and reuse
the existing pipe readiness scan and bounded scheduler wait.
Return readiness per output set, preserve input sets on EINTR, and
report EBADF for a closed selected descriptor.

Both architecture probes pass. Six original LA select cases exit 0
with 68 TPASS; the unsupported legacy variants retain TCONF.
Six original LA poll/ppoll cases exit 0 with 58 TPASS. Full LTP,
platform and original basic were not run.

AI assisted diagnosis, implementation, verification, and documentation.
```
