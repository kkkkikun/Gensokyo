# 2026-11-25 带描述符的 ppoll 与管道就绪

接续[零描述符](2026-11-25-empty-ppoll.md)。从原 LA 盘取 `ppoll01` 和 `poll01/02` 的 musl/glibc，保持真实库、二进制和断言。poll02 有原 8.25 s 的请求采样时间，所以新 profile 每项 15 s。原 kill 组的 5 s 预算不变。

## 原基线

`run.8DJYPUR0` 任务、取回均0，dirty 归档 SHA256 `d87b51661e1cff7fa2c7584647f0951bf0a818233e1f97cc5c266284c3b71480`。两种 libc 每套三个原 ELF 均 exit1。每套 poll01 两个管道输入/输出 TFAIL，poll02 七个采样 TFAIL，ppoll01 八条控制断言通过、十二条带描述符的断言失败。调用已解码，但统一以 EOPNOTSUPP 拒绝，故未知 syscall 数不等同于失败数。完整日志 `logs/remote/run.8DJYPUR0/logs/ltp-probe.EQ5t8VeI/`，串口 SHA256 `cf8d944373f20b61607cb0e6d564d44bdda0490fa9964404875b072e05d10146`；六项资源平衡。

按[设计](../design/pipe-ppoll.md)接入真实环状态/端点寿命、pollfd 快照、普通文件默认就绪与非正常描述符的 ABI 行为。在有限任务数上无分配重试，最终只在多项数组捕获时分配。定向覆盖 EOF、管道缓冲/容量、重复与无效项、信号和真实定时等待。

## 服务器配置

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、断网，nightly2025-05-20，QEMU10.0.2，guest 1GiB/smp1。WSL 入口串行 `proc-stat-check`、`ltp-la-pipe-poll run.RDUEbjw6`、`ltp-la-kill-group run.RDUEbjw6`。原只读 LA `pre-20250615`（ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`、资产 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）。

## 双架构定向

`run.hSqgpL5K` 任务、取回均0，dirty 归档 SHA256 `4cefb494e55af896303398e4df4e8707c204ff1eb54b19089fecfa2e1a577ad4`。298 宿主测试、四组 Clippy、原生 RV/LA 探针、双架构 wait-rusage、既有 exec/ABI 和两个构建通过。本地 29 个 Python 测试、脚本语法及 RV 用户探针链接通过。

原生串口 `logs/remote/run.hSqgpL5K/logs/proc-stat.loB2TTiG/{riscv64,loongarch64}/serial.log` 验证空/满管道、写端与读端最后引用、重复及无效 fd、不消费数据、缓冲数据和 HUP 并存、读尽后的 EOF、真实截止、实际 S 后写入/HUP 唤醒与 SIGINT 中断。双架构 children18/reaped19、unknown0、帧与 namespace 堆平衡。恢复默认 RV SHA256 `5e54fe1cdf19cd187380f2da6c126eb20163270da550b2fd4a8570b6fa887d96`，LA 为 `d5144fe4421b5a0b2136997db44a6a21efd772de75608b7186a972e338d82d01`。

## 原小批复跑

`run.2heAoVSb` 首次复跑任务、取回均0，dirty 归档 `d54bca643b5b976a5d107cc95f96c938f24d64ef5d2e0862f513e1d6cce0692a`。两套 poll01 各 2 TPASS、两套 ppoll01 各 20 TPASS、musl poll02 七组 TPASS，五项 exit0。glibc poll02 六组通过、100 ms 组在原阈值 537 μs 下截尾均值 100618.44 μs，记录 `slept for too long`，exit1。六项均无资源失衡、故障、超时或完整性错误。日志 `logs/remote/run.2heAoVSb/logs/ltp-probe.ZZ0SZy7w/`，串口 SHA256 `f9f0dc7a1431869400f65366a08d4e5785a4c95d3505e422a5ed3a76b968f6b5`，夹具前后均 `991fa0281ad2c31fda08a116a6df5cbac1052fa1428939388f9e1e5e23c19905`。

`run.zhNZhvwX` 原 kill03/06/08 各两套全 exit0/unknown0，共 10 TPASS，资源平衡。任务、取回均0，dirty 归档与第一次复跑相同。串口 `logs/remote/run.zhNZhvwX/logs/ltp-probe.bqG1qrei/serial.log` SHA256 `758cbd40d53a3ff9437f92376028db34ca99bc241e3de82f143abd9de79deb5e`，夹具前后均 `1e7650ab8cf7e270ad880ef38bf563bc07fbd3aaec23c86b5c63ff103f50f7be`，实际 LA 探针 `76f76a7cb9ffbc9787b625289e875848578098bb3d07327adf7bfc503f1ce4aa`。原 ELF/库、符号链接和 5 s boot-plan 与上轮一致。

## 定时阈值复核

`run.yiC6Gd8I` 用与第一次复跑字节相同的探针内核 `dd21e772aec13e7798b2b3960f94e71005ca928426f35b9fbd2f88fc8a41b3f2`、样本、库和 15 s boot-plan 复测。五项仍 exit0，glibc poll02 同一组截尾均值 100539.89 μs，超过 100537 μs 阈值 2.89 μs，exit1。dirty 归档 `2546d08a6c26145a6d5ffd8a023a71075c5cfeca0de57e80b85b482827268a9e`，证据 `logs/remote/run.yiC6Gd8I/logs/ltp-probe.HIDqvCIK/`，串口 SHA256 `b5ce826043003a3ed6b28ebdbce96700e41b1beb9e0543566112ce4262219160`。

临时诊断 `run.l68lPiVC` 在原 ELF 退出后记录 100 ms 组的 deadline 迟到和完成处理，避免在采样过程中打印。glibc 最大迟到 6.60 μs，最大取样后完成 104.65 μs，二者平均合计 71.089 μs；musl 最大迟到 6.23 μs，最大完成 85.25 μs。诊断构建六项均 exit0，glibc 该组截尾均值 100436.22 μs。此运行没有复现阈值超标，直接观测仅适用于所测样本；未将此前超标归因于单一组件。dirty 归档 `73233897f68d306eca68c6df925dd04c61a2007786e74bb03aa95ecf1850acb6`，诊断内核 `4c0a7f9347e5907dac9461506976404c8669fe4b15c4a9c2f8a83bd3113f0fd8`，串口 `logs/remote/run.l68lPiVC/logs/ltp-probe.avkD8DQd/serial.log` SHA256 `934af536b720962e961146a132bdb4fd48335f38655dad6d5271b77d959e35c8`。临时诊断已撤出源码，复现补丁保存在 `logs/pipe-poll-latency-audit.patch`（SHA256 `ff9515b51112f77e43e7a1127efc9da360de89f03fdbcae577ded4fbfc0acc9b`）。

正式复跑消除零/单项的分配和输入范围的重复页表检查，保留完整读权限及 revents 写权限校验。没有调整原样本、时钟截止计算、预算、信号机制或测试阈值。

## 最终验收

`run.dnsjhoNg` 重跑双架构 `proc-stat-check`，任务和取回均0，dirty 归档 SHA256 `8842e72d11744d313e60be6e1d2298363861ab4efaca4157f7b2f287a3a88271`。298 宿主、四组 Clippy、双架构正反例及 wait-rusage、既有 exec/ABI、默认构建全部通过。定向 `logs/remote/run.dnsjhoNg/logs/proc-stat.eK2xhoUB/{riscv64,loongarch64}/serial.log` 保留全部断言，children18/reaped19、unknown0、资源平衡。默认 RV SHA256 `1a69ee352d00eee16ddbb10f8c20071bd71020fd6e07615d6ca9e92311cdd527`，LA 为 `e2f82b392c17d29a526227df64e643125058a7514fd5d8d3ee782a1c3bfb0638`。

`run.XAjQudT7` 无诊断的最终原小批任务和取回均0，dirty 归档 SHA256 `7791a56fc9488cac6b3922a3f9d2339bf64ab6556f41d715bf73ce169fc2e96e`。完整证据 `logs/remote/run.XAjQudT7/logs/ltp-probe.LezSdQZi/`，串口 SHA256 `ac5bac1116bbfd707d2fd82f7949633fdf0671d10604fa5400c4dd59b2538707`，只读盘前后均 `365894c812e82f5e0292aa305a578ecd7b2dfc2fccd3af1b08355da13ffa187e`，实际 LA 探针 `21e4895f72932d435b4752b731e4bbd3eda45bffbc1d69ac8356624fae29d156`。

| 原 ELF | musl | glibc |
|---|---|---|
| poll01 | 2 TPASS，exit0，unknown0 | 2 TPASS，exit0，unknown0 |
| poll02 | 7 组 TPASS，exit0，未知 167 | 7 组 TPASS，exit0，未知 435/167/179 |
| ppoll01 | 20 TPASS，exit0，unknown0 | 20 TPASS，exit0，unknown0 |

共 58 TPASS，六项资源平衡、无 TFAIL/TBROK/TCONF、超时、用户故障或完整性问题。glibc poll02 的 100 ms 组截尾均值 100106.22 μs，musl 对应 100260.67 μs，均在 100537 μs 阈值内。保留此前两次 glibc 超标；本轮数据不足以把波动全部归因于分配。

`run.fIG9zmFQ` 最终原 kill 组六项均 exit0/unknown0，共 10 TPASS，资源平衡，任务、取回均0。dirty 归档与最终 poll 相同；实际探针 LA SHA256 `c749d9fb0dfe41b2e472146c58d91983bcbb37364443eb8bd691d7645cd05b9a`，串口 `logs/remote/run.fIG9zmFQ/logs/ltp-probe.1jKJjLR9/serial.log` SHA256 `83aae748556891ac53d388593726716c9133ece0b189517747fab2cda532a053`，夹具前后均 `0456aeebaba9b58031aa4e3f54471b5c5c1db1c668adfae66722d5d05c1bc21b`。三轮最终默认产物分别一致。同批程序、库、符号链接和各自 boot-plan 与基线保持，原 kill 的 manifest 摘要仅因新增 profile 改变。

原 wait403 和原盘无法访问第二分区的 mount/umount 继续沿用既有结果。本轮未执行全量 LTP、原盘 basic 或平台评测，正式裁定字段留空。

## 提交草案

```text
feat(fs): poll actual pipe readiness and endpoint closure

Snapshot bounded pollfd input and derive readiness from the same pipe
ring and endpoint ownership as read and write. Report hangup and
invalid descriptors, preserve timeout and signal handling, and keep
zero and single descriptor waits off the allocator.

Verify blocked reads, close, timeout and signal cases on
RV64 and LA64. The six original LA poll/ppoll cases give 58 TPASS
and exit 0, and the original kill six give 10 TPASS and exit 0.
Preserve both earlier glibc timing failures and the audit separately.
Other descriptor types, full LTP and platform remain outside this run.

AI assisted diagnosis, implementation, verification, and documentation.
```
