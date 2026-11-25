# 2026-11-25 SIGINT / SIGTERM 默认终止

上一轮原 LA `clock_nanosleep01` 的 musl/glibc 均在 `SEND_SIGINT` 路径后因 `kill(child, SIGTERM)` 返回 EOPNOTSUPP，TBROK/exit2，原证据 `run.Pnq0j2Cb` 两个 `case-00.serial.log`、`case-03.serial.log`。对照 LTP 原辅助函数，子进程睡 500 ms 后尝试向父进程发送捕获的 SIGINT，发送失败便退出；父进程随后尝试清理并等待子进程。默认 SIGTERM 和捕获 SIGINT 是两种不同的动作。定位和来源见[上一阶段](2026-11-25-clock-probe-environment.md)与[来源](../references.md)。

[设计](../design/default-termination-signals.md)记录默认 SIGTERM/SIGINT 的外部发送和调度交付。已注册的捕获动作目前仍需要用户信号帧。该限制影响原休眠用例的信号断言。两架构共用同一生命周期，无新增 unsafe。

## 服务器

固定学校镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，非特权、断网、8CPU/16GiB、nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。依次运行 `proc-stat-check`、`ltp-la-clock-sleep run.RDUEbjw6`、`ltp-la-wait4 run.RDUEbjw6`、`ltp-la-core run.RDUEbjw6`。只读 LA 原资产、两套 libc 字节，时钟小批 15 s、原两个小批 5 s，均沿用上一轮。

`run.jJcfmCxg` 定向任务及取回均0，dirty 归档 SHA256 `3b58ec9546f99aac6c461786c1f2138a6c0d22bed55eb1680aa27bfb8b864e8c`。298 个宿主测试、四组 Clippy、两个默认构建以及双架构定向、wait-rusage、原 exec/ABI 均通过。宿主新增用例验证屏蔽的忽略 TERM 在改回默认前保持 pending、重复信号合并、fork 不继承 pending。

定向日志 `logs/remote/run.jJcfmCxg/logs/proc-stat.2xTFSKGX/{riscv64,loongarch64}/serial.log`，实测终止休眠组、屏蔽 TERM 后继续完成管道读取、取消屏蔽后终止、忽略 INT、拒绝捕获的 INT、监督者权限、自发 INT 和保留僵尸等待状态。两边 children7/reaped8、unknown0，帧和 namespace 堆平衡。默认 RV/LA 内核 SHA256 分别为 `c7d6c891d06e6cc29f51ee1c35ad5126ea0da753824a62ba7494d13e820127e6` 与 `62e4342f4b9bfa49c2299745a904448deb6c8b6b66196821f60a86b6676e1295`。

### 原时钟六项

`run.1MMrhfWP` 任务和取回均0，dirty 归档 SHA256 `ee37d9cf4ab35be09134b60aaf7c917548a9e73fb06b27c86b5237108d22a18b`。原 ELF、运行库、符号链接、选择清单与 15 s boot-plan 与 `run.Pnq0j2Cb` 字节相同。完整日志 `logs/remote/run.1MMrhfWP/logs/ltp-probe.7omCIL8N/`，串口 SHA256 `02d89cbe87c4e567a41347f25ccae1d54472b2e55be436af2d41b7dff5af4c7f`，夹具前后 SHA256 均为 `30427610026428a525415c4ae84080d2b1708a9a58965179bc0d708e2225ceb1`，实际 LA 探针内核 `8e292a9159e2b35cd02d072b1260c7795bc46f21339b26f815a2ffead6853671`。

| 原 ELF | musl | glibc |
|---|---|---|
| clock_nanosleep01 | 6 TPASS、1 TFAIL、2 TCONF，原 SIGTERM cleanup TBROK 消失。libc 休眠未被捕获的 SIGINT 打断，剩余时间断言失败。直接 syscall 变体再次等 SIGINT 时触及 15 s 预算 | 同左 |
| clock_nanosleep02 | 10 ns，7 组 TPASS，exit0，未知 167 | 10 ns，7 组 TPASS，exit0，未知 435/167/179 |
| clock_nanosleep04 | 4 TPASS，exit0，unknown0 | 4 TPASS，exit0，unknown0 |

六项资源平衡、无用户故障，时钟小批中仅两套 01 超时。任务状态0代表完成采集。01 的剩余时间断言与直接变体超时保留，后续需要真正运行捕获处理器、恢复用户寄存器并按相对模式写回剩余时间。03 依赖时间命名空间，本轮未运行。

### 原 wait4 和 core

`run.XussZRso` 原 wait4 六项任务和取回均0。两套 wait401 各 3 TPASS、两套 wait402 各 1 TPASS，四项 exit0；两套 wait403 仍因 tainted ENOENT 产生 TBROK/exit2。六项 unknown0、资源平衡。串口 `logs/remote/run.XussZRso/logs/ltp-probe.ubyFUp3i/serial.log` SHA256 `31584846ff41ab4df05a49b13cc15ef297161b1aaed122e9351b82710bfb77ee`，夹具前后均 `bd352665e2e2c0536cd17d16513e677ac484256ea37263bab3ddfd2bae6404ac`。

`run.Jnjc1esJ` 原 core 六项任务和取回均0。两组 exit01/getpid01/getppid01 分别各 1/100/1 TPASS，合计 204。全 exit0、unknown0、资源平衡，保留上轮曾出现的 glibc getpid01 超时证据。串口 `logs/remote/run.Jnjc1esJ/logs/ltp-probe.26QMk0Zo/serial.log` SHA256 `0c556a77f6de8ecf763fc3ccbd3c2a71824ff7a33b84019567dcb57cd09098ad`，夹具前后均 `a59a8f539fd511a43f094080c738ecb154c23f6f4bb0fc879bb25483b085eda9`。

wait4/core 两轮 dirty 归档均为 `3b7c716f803284b998bb9e930fc6d93e4f3ede8bb690f55d471d8bce0b1260f2`，实际探针内核 SHA256 均为 `96db581ef93af43b5855c8c532cdc0b32766f70c26e3614894299d47bc9ad131`。原 ELF 与库摘要、符号链接和 5 s boot-plan 分别与上一轮一致，全部服务器运行恢复的默认内核与定向构建一致。原盘 basic、全量 LTP 和平台本轮均未运行，原盘缺分区两项沿用已存结果。

## 提交草案

```text
feat(task): deliver default SIGINT and SIGTERM

Queue standard termination signals for compatible dispositions and
deliver them through the family stop path before user reentry.
Preserve masking, ignored dispositions, supervisor protection, and
the existing wait status of zombie targets.

Verify default termination, signal masks, and reap on RV64 and LA64.
Both original clock_nanosleep01 cases now reach the captured-signal
failure and time out. Both 02 and 04 pairs and the six core cases
exit 0. The wait4 observations retain the two tainted blockers.
Caught handlers, signal frames, and full LTP remain unverified here.

AI assisted diagnosis, implementation, verification, and documentation.
```
