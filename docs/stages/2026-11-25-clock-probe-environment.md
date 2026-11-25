# 2026-11-25 原 LTP 时钟休眠小批

承接[时钟休眠阶段](2026-11-25-clock-sleep.md)。从 LA 原盘选 musl/glibc 的 `clock_nanosleep01`、`02`、`04`。01 检查参数和信号打断，02 测相对睡眠的实际时长，04 检查绝对睡眠。03 需要时间命名空间和 `/proc/self/timens_offsets`，不在本轮。原实现与 LTP 源码的对应关系见[来源](../references.md)。

## 基线

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，非特权、断网、8CPU/16GiB、nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。既有 WSL `bash scripts/remote.sh ltp-la-clock-sleep run.RDUEbjw6` 使用只读 LA `pre-20250615` 原资产，ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，资产 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。

`run.oCJW32PW` 任务、取回均0，dirty 归档 SHA256 `b6b737fdd9d7b8624c208d58e9c0012f40b259c9aa36e66a7d23e317315113c6`。按原 runner 的 5 s 预算，两套 01 各前三条 EINVAL 断言 TPASS，随后至信号中断用例超时；两套 02 均因 `tst_virt` 打开 `/proc/cpuinfo` 得 ENOENT，TBROK/exit2；两套 04 各 4 TPASS/exit0。原 glibc 02 还记录一次 435。证据 `logs/remote/run.oCJW32PW/logs/ltp-probe.HvW4J0AC/`，串口 SHA256 `e2eb7ea78f84a142c5012e833e9af272be3c46217c9f153b5fbb20e997e8fc42`。

## 改动

[CPU 信息和时钟分辨率设计](../design/clock-probe-environment.md)详述数据来源、内存边界和双架构差异。保留原 `wait403` 和原盘缺分区的 mount/umount 失败。clock-sleep 预算从 5 s 调到 15 s，因为 02 原始默认采样请求耗时本身即 8.25 s。未调整原程序参数或判定阈值。

仅加 CPU 视图的中间复验 `run.8fNdWWEn` 任务、取回均0，dirty 归档 SHA256 `548fef315bd08215b30370c3c2339396aad2a345db76cc8b064a2d0e28db7244`。两套 02 都打开了 CPU 视图，并完成 7 组计时采样。但 114 返回 ENOSYS，原程序报告 `TCONF: clock_getres() not available`，随后仍读取局部 timespec。日志报出了 4831977472 ns 和 16928768 ns 两个不可信值，计时阈值因此偏大，不能据此接受改动。两套 01 在 15 s 预算下从原 5 s 超时推进到 `kill(SIGTERM)` 的 EOPNOTSUPP 清理错误，仍 TBROK。证据在 `logs/remote/run.8fNdWWEn/logs/ltp-probe.MxQ8yabg/`，串口 SHA256 `f0399b4c79c1e80f42fc509cb08aa78e3923406210e2ca6e9767303f2fca55ff`。

补充 `clock_getres` 复用 113 的 time64 输出路径，运行频率决定分辨率，查询不会改变计数器或定时器状态。导出的 `/proc/cpuinfo` 没有虚构模型字符串，LTP 虚拟化判断与阈值逻辑由原程序自行执行。

## 定向验收

`run.FjqAYq0L` 执行 `proc-stat-check`，任务、取回均0。dirty 归档 SHA256 `cd1cda77c24d02b6b73456ba4c74c4f7c2ee68dfad335cf17d7fa8ef6b0b17da`，297 项宿主测试、四组 Clippy、RV/LA 默认构建、两架构定向和 wait-rusage、原 exec/ABI 均通过。本地 Python 29 项通过。

双架构原生探针 `logs/remote/run.FjqAYq0L/logs/proc-stat.NwEfkNcF/{riscv64,loongarch64}/serial.log` 核对 CPU 架构、逻辑 ID 和真实计数器，读至 EOF、拒绝写入，并由 CPU 视图的 10,000,000（RV）和 100,000,000（LA）ticks/s 算出 100 ns 与 10 ns。验证了空输出地址成功、无效时钟 EINVAL、坏地址 EFAULT，以及既有 R/S/Z、休眠和回收。默认 RV 内核 SHA256 `4f548b79b857fce60ad5f573d550d605f3662ceb78b0d5daa7678c462b99d5e3`，LA 为 `e4b60d56211e359b22bc89d2c07a0d705db8c219c9b71b0e0cceb4a6d1d0435d`。

## 原时钟小批复跑

`run.Pnq0j2Cb` 执行 `ltp-la-clock-sleep run.RDUEbjw6`，任务、取回均0。dirty 归档 SHA256 `5f3756aa05e851700ebda885d6dedd3fa86e0e10d46916714dd8302f979a8437`。证据 `logs/remote/run.Pnq0j2Cb/logs/ltp-probe.gFTqoU0d/`，串口 SHA256 `80ab58749c2d13b92b372eeca00957f09dee3fc5aae4135463dbaeeaccc15e0c`。只读子集盘前后 SHA256 均为 `f4a7febf53b4a944c9a68d2eed843b176a5c01392aa4dea7d3260250c58b0659`。实际探针 LA 内核 SHA256 `b3fac205f5abb70cc43628aa90a259fde9d55b8f7f300ca0b11e5f5e9caf40c5`，其 boot-plan 为 15 s/项。

| 原 ELF | musl | glibc |
|---|---|---|
| clock_nanosleep01 | 3 条参数 TPASS，SIGTERM 清理 EOPNOTSUPP，TBROK/exit2 | 同左 |
| clock_nanosleep02 | 10 ns 分辨率，7 组 TPASS，exit0，剩余未知调用 167 | 10 ns 分辨率，7 组 TPASS，exit0，剩余未知调用 435、167、179 |
| clock_nanosleep04 | 4 条 TPASS，exit0，unknown0 | 4 条 TPASS，exit0，unknown0 |

02 的 1 ms、2 ms 组阈值均恢复至 450.01 μs，七组都实测达标，114 无未知调用或 TCONF。167、435、179 分别为 prctl、clone3、sysinfo；这批保留尚未覆盖的调用，prctl 走原测试默认 timer slack。01 的信号打断和剩余时间两类断言未完成，03 未运行。六项资源平衡、无超时、无用户故障、无完整性问题，保持正式 LTP 和平台裁定空值。基线、中间和最终的 ELF/运行库摘要、符号链接和清单项相同，中间与最终的实际 boot-plan 与选择清单完全一致。

## 既有小批复验

原 wait4 六项 `run.dCp2N89Y`，任务、取回均0，dirty 归档 SHA256 `610711e45c26ee5415cf8895c1871f657913b62956da810d8d6a55adea2e13df`。原两套 wait401 各 3 TPASS、两套 wait402 各 1 TPASS，四项 exit0，另两套 wait403 仍 tainted ENOENT/TBROK/exit2。六项均 unknown0 且资源平衡。5 s 预算、原 ELF/运行库、符号链接、程序清单和 boot-plan 与上一轮一致；选择清单中的 manifest 摘要因新增类型而变化。串口 `logs/remote/run.dCp2N89Y/logs/ltp-probe.YZyhkZHf/serial.log` SHA256 `d23fea7f83244ab4ab87788030513672db6f9c10d8e457a2eff456ade542cacc`，夹具前后 SHA256 均为 `aabd8e024345ab336123be867ef1db39fe5a42f0420c4416dce648b896e0e4dd`。

原 core 首轮 `run.oWMwTS0d` 取回完整结果（dirty 归档 SHA256 `c74b0e308a33bfbe0de39adc5f4af645490d7a792e5f4f5791dce10774c27068`）。glibc getpid01 已输出 97 条 TPASS，在 5 s 监督预算内未完成。实际截止 tick `1236660588`、观察 tick `1237763764`，99 个子进程最终全部由进程族回收，帧平衡、namespace 堆平衡，未记录未知调用、用户故障或 fork 失败。另五项 exit0。原证据保留在 `logs/remote/run.oWMwTS0d/logs/ltp-probe.8WGqkOpq/`，串口 SHA256 `e41c8601303620b3675c370a2b903f5dfab6ef76bc3a166eb7d57f8072397751`。原样本及 5 s 预算单独复跑，避免以 runner exit0 代替用例验收。

复跑 `run.AGKJCmBd`，任务、取回均0（dirty 归档 SHA256 `4c0393ef48633702a1b0badc008ce2838e22cfd2505df16901fc0ea9aedfaa19`）。glibc getpid01 完成 100 条 TPASS 并 exit0。两种 libc 的 exit01/getpid01/getppid01 各 1/100/1 条 TPASS，总计 204，六项均 exit0、unknown0、资源平衡。两轮 core 的探针内核、原 ELF 和运行库摘要、符号链接、选择清单与 5 s boot-plan 字节一致。一次同态复跑通过，首跑超时根因未确定。串口 `logs/remote/run.AGKJCmBd/logs/ltp-probe.e0PA4sgb/serial.log` SHA256 `3e19363fd9853d0f220390be59de3e6433c52ed22cc9fea2e1dc2c2167e334e8`，夹具前后 SHA256 均为 `85d69e8a125c9b630ed025d23a9f38acf94634a9bf4089c6bda44c1d00ebfa4a`。wait4 和两轮 core 的实际 LA 探针内核均为 `a1d17a00b6772de3e36dcb678dff8bd880ddf69331107417fd62b363583b239c`，时钟小批因 15 s boot-plan 单独构建。所有最终运行的默认 RV / LA 二进制分别一致。

原盘 basic、全量 LTP 和平台本轮均未执行。原官方盘缺少 `/dev/vda2` 的 mount/umount 两项沿用历史结果。工作树继续保留，暂存区空。[AI 使用记录](../ai-usage.md)

## 提交草案

```text
feat(time): expose CPU information and clock resolution

Expose the active logical CPU and its hardware timebase through procfs.
Derive clock_getres from that timebase and use the existing time64 copyout.
Add the original LA clock-sleep profile with a budget for all default samples.

Both LA clock_nanosleep02 cases complete seven timed groups at the reported
10 ns resolution, both 04 cases exit 0, and 01 still stops at signal cleanup.
Dual-arch directed checks and the original wait4 observations hold.
The first core run hit the 5 s limit in glibc getpid01. With identical inputs
and kernel, the repeat reached 204 TPASS with all six exit 0. Keep both logs.
Full LTP and platform testing were not run.

AI assisted diagnosis, implementation, verification, and documentation.
```
