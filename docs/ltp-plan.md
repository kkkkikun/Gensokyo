# LTP 早期接入与定向修复

2026-11-24 times收口：run.062bb344 core六原ELF保持主体TPASS/exit0，103/227 unknown保留；本轮未扩大完整LTP。原盘adjudication-cd91456f各30/32，不能据此称LTP计分结果。后续按真实机制扩少量原LTP再定方向，LA链单列；[本轮记录](stages/2026-11-24-times.md)。


2026-11-23 execve收口run.96b53ba3：本轮core六原ELF保持主体TPASS/exit0、资源平衡，unknown103/227保留；random十项上轮通过，本轮未重跑。原basic原checker各29/32，不是LTP或官网分数；[阶段证据](stages/2026-11-23-exec.md)。下一扩批按真实新阻塞选择，不重复全LTP。


2026-11-23增加nofile profile（仅getrandom04×两libc）与native ltp-nofile，先单失败再random相关十项，避免每次全套。Task实际限制与FD分配约束已接通；原04两项由setup EPERM推进至主体TPASS/返回100。其余unknown仍保留，详见[阶段](stages/2026-11-23-nofile.md)。


2026-11-23新增tests/regression/ltp-profiles.json（core三项/random五项），scripts/ltp-profile.py先校验固定有界选择并记录manifest SHA；native -Task ltp-random复用原资产。report按selection.json列出实际/缺失，旧记录仍默认core，重复/未选ELF为integrity error；原ELF/库未改。随机profile的04先被NOFILE EPERM挡住，应实现真实可继承软限制和FD分配约束后再验，不空返成功。参见[当前阶段](stages/2026-11-23-getrandom.md)。

以下为前序阶段按run保留的历史记录；其“当前/下一步”不覆盖上面的最新检查点。


2026-11-23 ELF 生命周期收口（Antigravity）：在完成 `shared-vm` 与 `job-control` 后，先以 `run.dbecaa2c` 证实 `musl/getpid01` 的 `fork ENOMEM` 源自 `vm-metadata=1`（主/解释器 ELF 缓冲滞留 `2 MiB` 堆），修复 `user_elf`/`disk_elf` 生命周期并在 `run.f3886909` 验证同六项原始 LTP 全部 `exited=0` 且主体输出 `TPASS`（`musl/getpid01` 峰值由 `2091504` 降至 `956480`、`children=101 reaped=102`，`unsupported=[3, 103, 227]` / glibc `[4, 278, 227]`；仍保持 `ltp_verdict=not_adjudicated`、`ltp_pass_count=null`、`platform_score_confirmed=false`，不外推全量 LTP 通过）。详情见[ELF 生命周期阶段](stages/2026-11-23-elf-lifetime.md)。

2026-11-23当前：FP/ABI由Antigravity推进后，Codex复审并修blocked SIGPIPE，接入实际getuid/gid、chown/chmod、基础fcntl。同六项最终run.54275bc0：两exit01仍TPASS/exit0，四getpid/getppid已越过临时目录所有权/权限，停在框架4096B、fd3、MAP_SHARED结果区EOPNOTSUPP。下一机制为真正共享页/backing/fork/回收，不用私有副本假成功；getrandom278回退仍保留。详见ownership-fd阶段，未宣称正式LTP得分。

2026-11-23进展（最新 `run.587c3586`，完成 `AT_EMPTY_PATH`/只读 `/proc/meminfo`/`SignalState`/`sched_getaffinity`/`ioctl`/`clock_gettime`/`prlimit64`/`writable-root` `/tmp` 与 `_Fork` `clone` TID 标志后重跑）：同批 6 个原始发布盘 LTP ELF（仍在记录在案的子集 FS/运行库适配与 probe boot-plan 下运行，非官网完整环境，不计作平台 LTP 通过：`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`）：
- `/musl/ltp/testcases/bin/exit01`：**`exited=0`**，`context resumptions: 42`，`children=1 reaped=2`，`unsupported=0`，输出 `exit01 1 TPASS : exit() test PASSED`。
- `/glibc/ltp/testcases/bin/exit01`：**`exited=0`**（首次跑通 `ld.so` 装载与 glibc `_Fork`），`context resumptions: 63`，`children=1 reaped=2`，`unsupported syscalls count=1 first=278 last=278`（`278=getrandom` 返回 `-ENOSYS` 后回退），输出 `exit01 1 TPASS : exit() test PASSED`。
- `/musl/ltp/testcases/bin/{getpid01,getppid01}` 与 `/glibc/ltp/testcases/bin/{getpid01,getppid01}`：均已越过 `ld.so`、`/proc/meminfo`、`/tmp` `mkdtemp` 与 `clock_gettime`，全部停在 `tst_tmpdir.c:287: TBROK: chown(/tmp/LTP_...,-1,-38) failed: ENOSYS (38)`（`musl`: `Exited(2)`、`unsupported=3 first=176 last=25`；`glibc`: `Exited(2)`、`unsupported=3 first=278 last=54`）。

当前下一门槛：补齐并验证 `getgid`/`getegid`（`176`/`177`）、遵循下层只读边界的 `fchownat`（`54`）、常用 `fcntl`（`25`）与基于真实熵池的 `getrandom`（`278`），再重跑 `ltp-probe` 暴露 `getpid01`/`getppid01` 本体需求；不因测试名简单而伪造常量或跳过真实缺口。

> 纠偏说明：下文 `run.364395ce` 原记录中将 syscall `135` 记作 `rt_sigaction`；核对 `/usr/include/asm-generic/unistd.h` 后确认 `134 = __NR_rt_sigaction`、`135 = __NR_rt_sigprocmask`。

2026-11-22进展（前序 `run.364395ce`，RV64 FP 现场接入后重跑）：同批 6 个原始发布盘 LTP ELF（`exit01`/`getpid01`/`getppid01` × `musl`/`glibc`，仍在记录在案的子集 FS/运行库适配与 probe boot-plan 下运行）**全部越过原 `cause=2` 启动浮点 fault**，首次暴露后续真实运行库/harness 缺口（`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`，不计作平台 LTP 通过）：
- `/musl/ltp/testcases/bin/exit01`：`Exited(4)`，`context resumptions: 10`，`children=1 reaped=2`，打印 `exit01 1 TPASS : exit() test PASSED`；因 `unsupported syscalls count=36 first=135 last=135`（原误记为 `rt_sigaction`，实为 `rt_sigprocmask` 返回 `ENOSYS`）触发 36 条 `tst_sig.c:215 TWARN` 导致退出码 4。
- `/musl/ltp/testcases/bin/getpid01` 与 `getppid01`：`Exited(2)`，`context resumptions: 4`，`unsupported=2 first=123 last=29`，阻塞在 `tst_memutils.c:91: TBROK: Failed to open FILE '/proc/meminfo' for reading: ENOENT (2)`。
- `/glibc/ltp/testcases/bin/{exit01,getpid01,getppid01}`：`Exited(127)`，`context resumptions: 17`，`unsupported syscalls=0`，在动态链接阶段报 `error while loading shared libraries: libc.so.6: cannot stat shared object: Invalid argument`。

当前下一门槛：优先排查并定位 `glibc` 动态链接器对 `libc.so.6` stat 返回 `EINVAL` 的具体系统调用路径（`unsupported=0` 说明不是缺失 syscall，重点查 `file.rs` 的 `fstat`/`fstatat`/symlink 或路径解析分支），随后结合真实输出决定最小 `rt_sigaction`、`/proc/meminfo`、共享映射/`mmap` 与 `execve` 推进顺序；不因测试名简单而伪造常量或跳过真实缺口。

以下保留早期 `run.28c3c370` 与 11/19 历史记录（不可覆盖上述最新观测）：已执行首批原始发布盘LTP ELF的小批启动探针（exit01/getpid01/getppid01×musl/glibc），没有重新编译测试。运行在明确记录的子集FS/运行库路径适配和probe boot-plan下，**不是平台完整环境**。先保留解释器/64页预算拒绝，再调整通用有界resident预算到256页；最终run.28c3c370六项均进入U态并cause2启动fault，trap编码独立解码为c.fsdsp/c.fsd，符合现有FS-off整数现场。无测试主体结果、无LTP通过数。完整SHA/argv/cwd/消息与已知环境差异见[pipe/LTP阶段](stages/2026-11-22-pipes.md)。

以下“未运行”是11/19历史计划，不覆盖上述实际启动尝试。新版观察器保留loader_rejected/user_fault/timeout/not_run和原始消息，ltp_pass_count=null；task0仅表示观测完整，不能把进入U态或TPASS字面量当平台计分。

2026-11-19。当前 **LTP 未构建、未运行，无通过数**。basic 的分层运行器不能直接称作 LTP 运行器。先固定实际来源和启动阻塞，随后从少量真实 LTP 开始；不等赛末才运行，也不在每次修复后重跑完整集合。

## 已直接读取的来源

本机官方套件 Git 对象固定 `8b58dd16d26d30f7c74d48d5832d870d3051b703`：`ltp-full-20240524/VERSION` 为 `20240524`。这固定的是比赛仓库中的 LTP 源快照，不擅称等同于未改动的 LTP 上游 tag。读取该ref的 build-oscomp.sh、include/tst_res_flags.h、exit/exit01.c、getpid/getpid01.c、getppid/getppid01.c 和 scripts/ltp/ltp_testcode.sh；未切换/修改参考仓库分支，未安装、全量构建或新增内核第三方依赖。

源码入口：[固定比赛源树](https://github.com/oscomp/testsuits-for-oskernel/tree/8b58dd16d26d30f7c74d48d5832d870d3051b703/ltp-full-20240524)。源文件保留原GPL-2.0-only或GPL-2.0-or-later声明；测试作为外部验证资产，不能复制其实现进内核后称原创。

build-oscomp.sh 分musl/glibc与RV/LA交叉工具链，RV musl有-march=rv64gc，还记录sysinfo头替换/过滤目录等比赛适配。不会直接照跑其make clean/不受限-j/全安装流程；需先在独立忽略构建目录、固定现有服务器镜像中完成单目标构建，记录原源码、实际适配和命令。未引入动态loader/FPU/auxv/TLS时，真实ELF可能在主体前失败，必须记为装载/启动ABI阻塞而非目标syscall测试失败。

## 首批候选（尚未运行）

| 稳定ID | 已读源码中的真实需求 | 放入首批的用途 |
| --- | --- | --- |
| exit01 | 旧test.h框架、libc初始化/退出、fork、wait与退出状态；setup/信号等辅助路径还需完整审查 | 接到当前已实现进程族，先揭示真实libc/harness启动阻塞 |
| getpid01 | 新tst_test.h框架；setup读取/proc/sys/kernel/pid_max；100次fork+wait；框架结果共享内存 | 不因名字简单就假定只需getpid；等待通用proc/文件及框架需求后运行 |
| getppid01 | 新框架；同一proc读取；检查父PID上界 | 不能把basic正父PID断言直接套用，也不能为测试名构造/proc常量 |

这些候选不修改内核对测试名的行为。`/proc/sys/kernel/pid_max`若实现应来自真实PID分配上界和通用proc节点；缺失时保留BROK/CONF等实际结果，不造文件内容让case过。

## 运行器验收与日常循环

登记每个case的稳定ID、完整argv、架构/libc、源ref、ELF/依赖SHA、机制标签、前置能力、超时和原日志。参数属于测试身份，不能只按文件名合并；每批构建一次，源码/配置变化使结果失效，不复用未核对的旧二进制。启动失败、not_run、用户fault、宿主timeout、runner_error单列，不能统称LTP FAIL。

该版本tst_res_flags定义TPASS0、TFAIL1、TBROK2、TWARN4、TDEBUG8、TINFO16、TCONF32。这只是消息flag，**不能未经核对就当作所有旧/新框架的最终进程退出协议**。新框架头说明共享内存立即累计子结果，当前私有fork不等于支持该共享区域。运行器应同时保存实际消息/汇总/退出码，核对该版本旧/新lib终态实现，并拒绝空结果、截断和矛盾证据；TPASS不能覆盖FAIL/BROK，CONF不是通过，WARN不能悄悄丢弃。

比赛脚本对每个程序不论ret值都输出 `FAIL LTP CASE <name> : <ret>`，因此不能见到字面FAIL就判失败，也不能只凭ret0判成功；需按固定版本框架和实际比赛judge协议分别保留判定，不能套basic START/END规则。

修复循环：单失败/启动阻塞→同机制代表小组→稳定核心→关键共享机制/候选版本的广覆盖。结果至少按memory/process/file、架构/libc和BROK/CONF原因聚合；修复进程等待不重跑无关网络，改页表/用户拷贝则扩大关联组。重跑失败集合从上一份完整终态摘要选取，不能用运行中摘要或删除失败达到“全绿”。全套仅在候选里程碑和交付前、具备条件后运行，日志与源码快照不清理。

下一实际工作为FD/exec与基本用户启动ABI、首个LTP真实ELF小批；不是已经完成自动选择或LTP判定器。当前已可用的basic循环见testing-cycle.md，日历目标见roadmap.md；Codex完成本次来源盘点和方案，未运行LTP，不描述成开发者已独立掌握。
