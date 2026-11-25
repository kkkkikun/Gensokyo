# 2026-11-24 LA64 LTP wait4 小批

从已验证的 pre-20250615 原盘选 wait401、wait402、wait403，musl 与 glibc 共六个原始 ELF。选择围绕 core 已覆盖的 fork/回收扩至非空 rusage、ECHILD 和 INT_MIN 边界。工具链与资产参见[msync 阶段](2026-11-24-msync.md)。固定学校容器 8 CPU/16 GiB，离线非特权，nightly-2025-05-20、QEMU 10.0.2、客机 1 GiB/smp1。原 ELF/库不改，仍用明确标记的只读 LTP 子集夹具。

## 基线与第一个共同缺口

`bash scripts/remote.sh ltp-la-wait4 run.RDUEbjw6`，`run.L5Fn5rkp`，dirty 源码归档 SHA256 `758461c7d3b2c3a5a8e33ff14380a9bebec638efb41f0f0054eb7ab6e0ff987b`，任务与取回均0。串口 `logs/ltp-probe.YDP6Plvg/serial.log`。musl/glibc 两套 wait401、wait402 各一次未知 260。wait401 同时有子进程找不到 `/proc/<ppid>/stat` 的 TBROK，父 wait4 返回 ENOSYS。wait402 期望 ECHILD，却因非空 rusage 被提前 ENOSYS。wait403 在框架检查 `/proc/sys/kernel/tainted` 时 TBROK，尚未运行其 wait4 断言。各项帧/堆审计平衡，失败完整保留。

对照 [LTP 20240524 wait4](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/wait4) 识别用途。以 [Linux v6.12 exit.c](https://github.com/torvalds/linux/blob/v6.12/kernel/exit.c) 核对匹配/回收先于输出，状态先于 rusage。按 [Linux v6.12 resource.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/resource.h) 核对结构。按 [Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c) 核对 RUSAGE_BOTH 及最大 RSS。独立实现真实 CPU timeval 与已提交用户页的峰值，未模拟 `/proc` 文件内容或改原测试。其余未记账字段为零，详见[设计](../design/wait4-rusage.md)。

## 定向与新旧小批

依次 `wait-rusage-check`、`ltp-la-wait4 run.RDUEbjw6` 和 `ltp-la-core run.RDUEbjw6`。


定向 `run.WNx9MRdA`，dirty 归档 SHA256 `c31bf249206f6a2446b562b03c579ac37e4e9eb0a87807ef2fb5f96419264f01`，任务/取回均0。295 项宿主、四 Clippy、RV/LA 原创 wait4 探针和旧 times/exec 回归通过。`logs/wait-rusage.LrrCUvaY/` 的两架构串口均 exit0、unknown0、children4/reaped5。探针验证 WNOHANG、未匹配输出未修改、真实 CPU timeval、已等待后代先释放再报告峰值、状态/rusage 错误先后和不重复回收。真实帧/进程及 namespace 堆平衡，两输入盘前后无变化。宿主单测检查 LP64 slot 与微秒转换。本机 Python 回归 29 项通过。times `logs/times-probe.z8GZEiRK`，exec `logs/exec-probe.HoDiJtyM`。

定向默认内核 SHA256 RV `65d5d05107b605ab3a530262ce5249bbab3a7bff292fc676e0c7b41699280d31`，LA `c042ea02ee5dbe141cee2c2c94b3640ff8dd4258d15c3d767713b8ac1efcabf1`。


新小批 `run.6LmHO4kh`（dirty 归档 `7027f25bb407d46d8e9aace81ceac256c4fb8d26f704fdbce435eb1e2d8b8efb`）任务/取回均0，证据 `logs/remote/run.6LmHO4kh/logs/ltp-probe.yftV22UA/`。选择清单、原 ELF 和逐文件库 SHA、符号链接、运行 boot-plan 与基线一致。子集前后 SHA `2c408b7d22eda1c9f6677ea6724be0ab8a10dd70630802ac21c28afa8501d445`，原串口 `a75f8992975806008eb1cf7f4df52ad1c3d8eadc3570a2909d083e4cc117f178`。实际 LA 探针内核 SHA `943e8c2af10a39c32064cc5233df79500175881d17ea1df4c6ce9cc052059fa5`。

| 用例 | musl 与 glibc 各自的结果 |
|---|---|
| wait401 | wait4 已返回正确 PID，WIFEXITED 成立，各 2 TPASS。子程序因 `/proc/<ppid>/stat` ENOENT 先 TBROK，退出2，导致 WEXITSTATUS 断言 TFAIL。用例进程 Exited(3)。 |
| wait402 | 确认带 rusage 的 wait4 返回 ECHILD，各 1 TPASS、exit0。 |
| wait403 | 框架读取 `/proc/sys/kernel/tainted` 失败，TBROK/Exited(2)。实际 INT_MIN 断言仍未执行。 |

新六项未知调用均0、资源平衡、integrity=[]、无用户故障或超时。两套 wait401/402 的原 ENOSYS 消失。保留四项失败的原因和原消息，混合 TPASS 不计为通过。


原 core `run.1VFhRBZX`（dirty 归档 `ef59563ed9bbea7f614b34e4bbf5ecc208971bd4535899e74269e19f6a9eb484`）任务/取回均0，证据 `logs/remote/run.1VFhRBZX/logs/ltp-probe.fz9SBXum/`。六个原 ELF、原库和 boot-plan 与上一轮 core 实测一致。夹具前后 SHA `f58e0943a174b442dbb1d76219e36b724adb462c4737f48a98fcad4490b36f32`，串口 SHA `88da0631fe4eba29bb279a062c59e5528e2e4d1bc5305945c92eba96861611ef`。实际 LA 探针内核与 wait4 小批相同。三轮恢复默认内核均与定向产物逐字节相同；归档的文档快照不同。两套 exit01/getpid01/getppid01 分别 1/100/1 TPASS，六项 exit0、unknown0，资源平衡，无超时、故障或完整性问题。

保留正式 LTP 裁定和平台分数空值。未跑全量 LTP、原 basic 或平台，原盘缺分区两项按历史结果保留。Codex 完成选题、原 ELF 双小批的有界验证、实现、原创双架构探针和文档。未暂存、提交或推送。提交草案 `feat(task): report reaped child resources through wait4`。
