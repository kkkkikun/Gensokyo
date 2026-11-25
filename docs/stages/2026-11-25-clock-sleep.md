# 2026-11-25 `clock_nanosleep` 和 LA wait401

上一轮 [PID stat](2026-11-25-proc-pid-stat.md) 后，glibc wait401 通过，但仍记录 4 次 syscall 115 未支持。审计仅在原始 ELF 的同批运行里打开，确认四次均为 `CLOCK_REALTIME(0), flags=0, {tv_sec=0, tv_nsec=1000000}, rem=NULL`，对应相对休眠 1 ms。musl wait401 没有 115。这与原 LTP 进程状态轮询的 `usleep(1000)` 一致。参考 [LTP 20240524 tst_process_state.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_process_state.c)。

基线 `run.pvzHF88P`，任务与取回均0。WSL 调用临时入口 `ltp-la-wait4-audit run.RDUEbjw6`，实现仅记录已解码字段及 rem 是否为空，真实 syscall 仍返回 ENOSYS。dirty 源码归档 SHA256 `0652bd4acea93bdb29e956846ab77f44a6d8e686cf0b4c1488494934b6bc25fa`，审计内核 `4e1b2ab1918e8562b14641c05cab44f74ac03c69ed558965bb622aa86b1271b8`。完整串口 `logs/remote/run.pvzHF88P/logs/ltp-probe.nTneEqLw/serial.log` SHA256 `be7038808115b7bb4c4c7a10f0873942a30097cc8f1151e99167801c99609bd7`，个案日志 `case-03.serial.log`。原 ELF 与共享库、符号链接、选择清单和 boot-plan 与上一轮 `run.xZB9iX2P` 字节一致。临时补丁仅保存在忽略目录 `logs/la-wait4-clock-audit.patch`，SHA256 `5fa98d362560bb18fea1b0739e2336fdb5d22688bf5da3e740154fced4863109`，适用于上一轮源码快照。正式实现没有这段参数采集。

[时钟休眠设计](../design/clock-sleep.md)记录真实截止、调度边界和资源生命周期。当前用已有协作式调度器，避免延续旧 101 号 syscall 的 trap 内等待，因为后者会让同一 hart 的父进程无法在轮询间隔继续运行。存在就绪任务时无需独占计数器等待；全部阻塞时沿现有边界轮询。没有扩展平台计分、wait403 tainted 或原盘分区行为。

## 固定服务器复验

使用 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、联网关闭、nightly2025-05-20、QEMU10.0.2。guest 1GiB/smp1，既有 WSL 入口串行 `proc-stat-check`、`ltp-la-wait4 run.RDUEbjw6`、`ltp-la-core run.RDUEbjw6`。两批从同一只读 LA `pre-20250615` 原资产提取，ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，资产 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。

### 定向回归

`run.YrrZU4fq` 任务与取回均0，dirty 源码归档 SHA256 `bbc1a09ffe55dede804be834fc10ec83489fe4acfe89254e766f6e84dbad3ba8`。296 项宿主测试、四组 Clippy、RV/LA 默认构建、两架构 sleep/proc stat 和 wait-rusage、原 exec 和 ABI 回归均通过。

`logs/remote/run.YrrZU4fq/logs/proc-stat.CQsJszr3/{riscv64,loongarch64}/serial.log` 记录两边的成功标志、exit0、children4/reaped5、unknown0，帧和 namespace 堆平衡。探针用真实时钟测量 250 ms 相对休眠和未来绝对截止未提前返回，验证零值、过期、无效字段、非法地址、未知或不支持的时钟、计数溢出和 rem 不变。父任务在子任务休眠时采样到 S，正常到期后成功回收；另一子任务在 10 s 休眠中收到 SIGKILL，其等待状态返回信号9，未留下截止状态。

默认 RV 内核 SHA256 `61b92c01f001f27e19305e047395df8eea41b7b42658fe0525ece880ce1ea2e3`，默认 LA 内核 `c0ef9874ce5b815fd50bce228d3f245ba452ce04c5337451e17f2034bc6e39fa`。探针串口 SHA256（RV/LA）分别 `a910dd7882cc3a5317722530d51c0791107cb13698c49ad2365041c5f2ece9dc`、`954dd22185556e103eb2002ea6b52bc6bc702e85a55120a45f15a377365cc2c2`。

### 原 wait4 六项

`run.OHNowpv3` 任务与取回均0，dirty 源码归档 SHA256 `1f275cfaed5f7470034850e05029e4b6b4bf56b5eb4027830de24439a7eb9c51`。完整证据在 `logs/remote/run.OHNowpv3/logs/ltp-probe.MoggWJT8/`。原 ELF 和运行库逐文件摘要、符号链接、清单、boot-plan 与审计基线、前轮样本完全一致。子集盘前后 SHA256 均为 `97cd9d12cdba593793a826c827f77758121c1ec2f8d9081045da7958545c3925`。串口 SHA256 `e2d48053ab246cc26eea03aed9f7d848a16a1c20f8e554dd04a0c85db254c1e8`。

| 原 ELF | musl | glibc |
|---|---|---|
| wait401 | 3 TPASS，exit0，unknown0 | 3 TPASS，exit0，unknown0（审计时 4 次 115 未支持） |
| wait402 | 1 TPASS，exit0，unknown0 | 1 TPASS，exit0，unknown0 |
| wait403 | tainted ENOENT，TBROK/exit2 | tainted ENOENT，TBROK/exit2 |

六项均资源平衡、未支持调用为0、无故障、无超时、无完整性问题。wait403 的 INT_MIN 断言仍未执行，正式裁定字段为空。

### 原 core 六项

`run.FVEfip9F` 任务与取回均0，dirty 源码归档 SHA256 `74f43176ea266c933e88922bc56f39857156cd2485b6bcf110750b6683c828b8`。原 musl/glibc 的 exit01、getpid01、getppid01 两组分别观察到 1、100、1 条 TPASS，合计 204。六项均 exit0、unknown0、资源平衡，无完整性问题。原 ELF 与库摘要、符号链接、清单、boot-plan 与 `run.SDrRTGvs` 完全一致。

完整证据在 `logs/remote/run.FVEfip9F/logs/ltp-probe.aMCJAbaK/`，串口 SHA256 `f983d90422734885962cf01ff5f914134b731b45f387201330d43b1a00b79ef4`，夹具前后均为 `9a7e25c952a048c464d2b1936380c301785d655373ab218b0952488c9139801e`。两批实际探针 LA 内核均为 `1e1d094a102b5f339bb642f76d61040d1e611385983583be287c2d2e3e98d6a7`，三轮默认 RV 与 LA 产物分别与定向构建一致。

全量 LTP、平台评测及原盘 basic 本轮均未运行。挂载与卸载两项继续使用原盘缺 `/dev/vda2` 的历史证据。[AI 使用记录](../ai-usage.md)记录本轮的定位、实现、测试和文档工作。

## 提交草案

```text
feat(task): suspend clock_nanosleep until its deadline

Decode the time64 request after restoring the kernel root and park the caller
until the hardware clock reaches the relative or absolute deadline. Retain
the independent watchdog budget and discard the deadline on task exit.

Verify timing, sibling progress, error paths, and cancellation on RV64 and LA64.
Both original LA wait401 and wait402 pairs exit 0 with no unsupported calls.
The six original core cases exit 0 with 204 TPASS. The wait403 taint checks
remain blocked. Full LTP and platform tests were not run. Caught signals,
sleep restart, and remaining-time copyout still require signal delivery.

AI assisted diagnosis, implementation, verification, and documentation.
```
