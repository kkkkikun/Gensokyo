# 2026-11-25 原 kill 组测例与零描述符 ppoll

接续[原 nanosleep 小批](2026-11-25-la-nanosleep.md)。从原 LA 盘选择 kill03 的错误参数、kill06 的负 PGID 和 kill08 的 PID 0 组信号。基线 `run.dpd20X4U` 任务与取回均0，dirty 源归档 `3f9f5d6b4ee64219293786b22c3801b20cdfe79c1f7a6b406b951c9e1f6b26ac`。两套 kill03 各 3 TPASS，两个进程组用例的两套 libc 各 1 TPASS，六项 exit0。但两套 kill06/08 各记录 5 次未支持的 73，四项合计 20 次。源码和 libc 的 pause 路径核对相符。基线日志 `logs/remote/run.dpd20X4U/logs/ltp-probe.N8Cq1bl0/`，串口 SHA256 `7093f98e9e42f75f756d0556695f8c7c8c29145b54f44ca0e1add3d1881edf71`，资源平衡。

见[设计](../design/empty-ppoll.md)。零描述符调用使用现有时基、信号状态和调度器，区分到期、可交付信号、被屏蔽信号与默认致命动作。非零描述符保留明确的 EOPNOTSUPP。两种架构共用的改动未更改 trap、VM 或 syscall 表分发以外的输出策略。

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、断网，nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。新增 WSL 入口 `bash scripts/remote.sh ltp-la-kill-group run.RDUEbjw6`，与原 wait4/core 一样每项 5 s，时钟小批仍 15 s。只使用原 `pre-20250615` LA 资产（ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）。

## 定向和原组测例

初版定向 `run.aFwF5KHx` 任务及取回均0，dirty 归档 `2cc547fc8757db6109becfc75810a848849bff70f8d039466a9e84a4dcd4b7ba`。两架构验证空组实际超时、原 mask 恢复、先有 pending 与实际挂起后交付、错误输入和回收。审查增加到期恢复旧 mask 时立即处理新近变为可交付的信号，另加自有覆盖。该首轮产物保留，最终产物标识单列。

最终原 kill 组 `run.POIoUM4L`，任务和取回均0、dirty 归档 SHA256 `aa35154165679363b3cb6ddf150c7c31e360c4ae39ecc6ed0b9a92e1ad6e3716`。musl/glibc 各自的 03/06/08 为 3/1/1 TPASS，六项 exit0、unknown0，总计 10 TPASS。四个原组用例曾有的 20 次 73 消失；初始 ELF/库逐文件摘要、符号链接、选择清单与 5 s boot-plan 均与基线字节一致。六项资源平衡，无 TFAIL/TBROK、超时、故障或完整性问题。

证据 `logs/remote/run.POIoUM4L/logs/ltp-probe.FpbGsgFt/`，串口 SHA256 `5943df1b9ad857263c1d85a3453c787158bcecf1b3490bdf5f4f6259a035d6b2`，夹具前后均 `5125666cc462747b82f0089b5e5f24f7f1d37ed02b0caf6c246a57f48e5691e7`，探针内核 `86f54f1093f261419bba8414eaa9d98026ecabcc436f995cb2f3aaa60bc31015`。默认 RV/LA 内核 SHA256 分别 `35de170fdce958cdde99046d1c0d39896b16da09850e9a06cb89ca42b83b9af0`、`5668d38d36abb91f42daf135bdc221941221f95a9c4b217a7814f8f5899698ac`。

## 原小批回归

`run.dKwqPvK1` 原时钟六项全 exit0。两套 01 各 12 TPASS、02 各 7、04 各 4，原 libc 坏指针跳过和 02 辅助调用未知序列维持。任务、取回均0，dirty 归档 `1cf9592ad3562eca0f139668414c3dba4c0ee77b0f04f41f925443347b40064a`。串口 `logs/remote/run.dKwqPvK1/logs/ltp-probe.RTkm2Vny/serial.log` SHA256 `308ef6ce9161dea4db02c82463f79f0616c30ed23ced3476fb4f9a46350e3f77`，夹具前后均 `42e49d4aabcd517e2cdd2f5d0ea8197f51a4bbd4fd47b605b11338b5d255c7d6`。15 s 的实际 LA 探针内核 SHA256 `92e2fe69ae2c9fa6bc3c2bf535b3811ff10e6574187be472a5877b8e8bac8c2c`。

`run.RHCoUx5W` 原 wait4 两套 401 各 3 TPASS、402 各 1、四项 exit0，两套 403 仍因 tainted ENOENT 而 TBROK/exit2。任务、取回均0，dirty 归档 `1e6044bbcc172dda6fb39dbb77ba6cf9c6e252073269c6d0640a342989976400`。串口 `logs/remote/run.RHCoUx5W/logs/ltp-probe.DJOdy3XE/serial.log` SHA256 `a8bed7de54bb9ac734b22c4106c7f48a5394da405b99865a6ccf83dffdc88c91`，夹具前后均 `b8b7f4b4d6a79385f806908140aacb2c94a9a0a25533ef4ff0d723b2299500ca`。

`run.nWdNmHUU` 原 core 六项 exit0、unknown0，两种 libc 各 1/100/1 TPASS，共 204。任务、取回均0，dirty 归档与本轮 wait4 相同，串口 `logs/remote/run.nWdNmHUU/logs/ltp-probe.K9jouv9T/serial.log` SHA256 `b35385f3599b413aa24c1a17cb7cd3d8687b44c559c9a885e647157e516f1802`，夹具前后均 `0fb3c8006b7a87edea881d58f20e5ea86ce30f346a476c710bdb3f97b43983f6`。原时钟、wait4 和 core 各小批的程序/库哈希、符号链接与 boot-plan 都与上轮一致。清单哈希因新增 profile 变化，原各项预算不变。wait4、core 与新组测例的实际 5 s 内核一致。各批资源平衡，保留旧失败与原盘缺分区两项；本轮未跑原盘 basic、全量 LTP 或平台。

## 最终双架构定向

`run.VXAkO61j` 任务和取回均0（dirty 归档 `8d7aa0c033113ebc602903248f3c02fdd47f2648dc334fbe906cfc52ec9ec35c`）。298 项宿主、四组 Clippy、RV/LA 原生探针、双架构 wait-rusage、原 exec/ABI 和默认构建均通过。本机 29 个 Python 用例通过。默认产物与四个最终原小批分别字节一致。

双架构见 `logs/remote/run.VXAkO61j/logs/proc-stat.V1gsTQGw/{riscv64,loongarch64}/serial.log`。探针验证零时长、真实 20 ms 等待、裸 timeout 写回、只读 timeout 保留结果、描述符非空仍拒绝、坏 mask/timeout 指针与大小、已有 pending 被临时 mask 放行、独立发送者等待真实 S 后唤醒无限期等待，以及到期恢复旧 mask 后先执行 pending 处理器再返回 0。两边 children15/reaped16、unknown0，帧与 namespace 堆平衡。

## 提交草案

```text
feat(task): wait in ppoll with an empty descriptor set

Suspend the caller on the family scheduler until its clock deadline or
a deliverable signal. Restore temporary masks before returning and
preserve Linux raw ppoll timeout writeback behavior.

Both architectures pass deadline, mask, EINTR, and reap probes. The
six original LA kill cases exit 0, dropping the 20 unsupported pause
calls. Clock, wait4 and core observations hold, including the two
wait403 taint blockers. Descriptor readiness, full LTP, and platform
testing remain outside this stage.

AI assisted diagnosis, implementation, verification, and documentation.
```
