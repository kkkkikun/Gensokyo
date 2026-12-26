# LTP 接入与演进记录

## 当前 LTP 覆盖与官网实测状态（2026-12-26，Run 22 实证）

截至 Phase 39（官网 Run 22 `74aaec8` 与逐字节一致远端 `-icount shift=1` 24 组回归），双架构默认启动计划已稳定覆盖全部四列 LTP 并长期保持满分余量：

- **默认用例规模**：`ltp-musl` **785 例**、`ltp-glibc` **801 例**（见 [boot-plan.conf](../config/boot-plan.conf) 与 [boot-plan-la.conf](../config/boot-plan-la.conf)）。
- **四列实测通过数**：`glibc-la = 5,192`、`glibc-rv = 5,142`、`musl-la = 5,089`、`musl-rv = 5,064`，四列合计 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**。
- **官网计分余量**：`ltp-musl` 合计 `10,153`、`ltp-glibc` 合计 `10,334`，双双稳定超过 `10,000` 封顶线，官网 LTP 功能分稳拿 **`1000 / 1000` 全满分**。完整扩容记录见 [Phase 27 LTP 满分余量扩容](stages/2026-12-15-phase27-ltp-margin.md)。

> 以下保留 2026-11-19 至 2026-11-26 早期 LTP 源审、首批小批探针与逐项推进历史记录，供过程溯源。

---

2026-11-26，冻结矩阵 `run.nk0mnCUl` 两架构各 16 个原始代表 ELF 全退出 0。默认比赛入口 `run.OUXVQt2c` 从两张原盘直接运行同一批，均 16/16 退出 0，分组和逐项标记已核对。两张原盘离线 basic 保持各 libc 30/32。[阶段](stages/2026-11-26-dual-candidate.md)

2026-11-26 原 LA `clone3-base`（`run.no5jXaEv`）八个 ELF 全退出 0，共 228 TPASS。两个 `clone302` 从基线配置跳过转为实际完成错误矩阵。[结果](stages/2026-11-26-clone3.md)

2026-11-26 原 LA `getrusage` 小批（`run.UvpUV7MC`）10/10 退出 0，2 TCONF、20 TPASS。`getrusage03` 辅助程序及大映射依赖保留。`wait403` 不在本小批。[结果](stages/2026-11-26-getrusage.md)

2026-11-25 原 LA `fs-stat`（`run.L3CUSLIM`）有 8/8 个 ELF 退出 0，12 TPASS。两套 libc 的 `fstatfs02/02_64` 已转正，`fsync02` 的分项见[阶段](stages/2026-11-25-statfs.md)。

2026-11-25，原 LA `file-sync` 的 8 个 ELF 复测 6 个退出 0，14 TPASS，2 TBROK（`run.XxrU5cZa`）。两项剩余样本均来自 `fsync02` 的 `fstatvfs` 准备阶段。[逐项证据](stages/2026-11-25-file-sync.md)

2026-11-25 原 LA `fallocate-base`（`run.vfAr0ZVd`）八个固定原 ELF 全退出 0，32 TPASS。保留 128 KiB 单文件上限，挂载和稀疏区间操作独立立项。[阶段](stages/2026-11-25-fallocate.md)

2026-11-25 原 LA `truncate-base` 用未修改的同一批 8 个 ELF 对照路径/FD 截断。基线 8 TPASS、8 TFAIL，最终 16 TPASS，8/8 退出 0。挂载、socket 与非 root 依赖分别留待后续。[阶段](stages/2026-11-25-path-truncate.md)

2026-11-25 原 LA `offset-vector` 小批从 `run.V8xtdBs1` 的 72 TPASS、2 TFAIL 变为 `run.QOW7h2fa` 的 74 TPASS、14 个 ELF 全退出 0。两次用同样的原始样本。需要命名 FIFO、稀疏文件或 `RWF_NOWAIT` 的测试分开验收。[记录](stages/2026-11-25-vector-v2.md)

2026-11-25，追加原 LA `fd-dup` 小批。选择 `dup03`、`dup06`、`dup201`、`dup203`、`dup206`、`dup207`，musl/glibc 各六项均退出 0，合计 26 TPASS（`run.hF2XrYNF`）。[逐项记录](stages/2026-11-25-fd-dup.md)

2026-11-25 LA 原 `futex-core` 小批收口：在 [ltp-profiles.json](../tests/regression/ltp-profiles.json) 新增 `"futex-core": ["futex_wait01", "futex_wait02", "futex_wait_bitset01", "futex_wake01"]`（`15 s` 预算，清单 `feb2b4e1...`，排除 `pthread_create` 依赖的 `futex_wait03`/`futex_wake02` 与 `55` 并发子进程触及固定 `2 MiB` 堆的 `futex_wake03`）。原 ELF 基线 `run.mTLs7jTV` 显示 `futex_wait02` 两套 libc 因缺 `MAP_SHARED | MAP_ANONYMOUS` 报 `EOPNOTSUPP (95)`；补齐 `FramePool` + `Rc<OwnedFrames>` 共享匿名页后，同一冻结快照（`6b51e92a`）串行验证 `ltp-la-futex-core`（`run.EAjVZvdU`，8 项全 `exited=0`、共 `26 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`、`unsupported = 0`、资源全平衡），并保持 `ltp-la-pipe-sig`（`run.9dXBLxEx` `150 TPASS / 2 TBROK`）、`ltp-la-pipe-io`（`run.yMNith6M` `18 TPASS`）、`ltp-la-pipe-poll`（`run.cRwQYVY4` `58 TPASS`）、`ltp-la-pipe-select`（`run.lhe0AzdC` `68 TPASS / 60 TCONF`）与 `ltp-la-pipe-pselect`（`run.ud9L1H5s` `22 TPASS`）零回退。均维持 `ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`；`futex_wait03`/`wake02`/`wake03`、`pipe13` 100 子进程、`select01`（`mkfifo`）、两套 `wait403` 与 `/dev/vda2` 缺口保留。详见[`futex-core` 阶段](stages/2026-11-25-futex-core.md)。

2026-11-24 `readv` 小批收口（Gemini）：新增 `"readv": ["readv01", "readv02"]` profile 与 `ltp-readv` 入口；基线 `run.a59a33fe` 4 原 ELF 全因 `ENOSYS(38)` 报 20 `TFAIL`，实现 `SYS_READV=65` 后 `run.49e15cf1` 全部 `exited=0` 且共 30 `TPASS`（`readv01` 各 10、`readv02` 各 5）；同快照复测 `preadv`/`pwritev` 8 ELF（`run.a2862ecd`，42 `TPASS`）与 `core` 6 ELF（`run.79fbbc24`）全通过，`unsupported=["3", "103", "227"]`（`exit01` `0`）保留。累计历史已观测 `36` 条不同原 ELF 路径（本轮复测 `18` 条），均维持 `not_adjudicated`/`platform_score_confirmed=false`。详见[readv 阶段](stages/2026-11-24-readv.md)。


2026-11-24定位小批收口：新positioned profile的pread01/02、pwrite01/02×两libc在原baseline全部失败后，run.fbf23279全部主体TPASS/exit0；core6 run.e3fe2182保持，unknown103/227保留。累计历史24个不同ELF路径（core6+random10+positioned8），本轮只复测14，不冒充同一快照24全跑或LTP平台分数。[阶段证据](stages/2026-11-24-positioned-io.md)。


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

## 2026-11-24 定位向量 IO

新增固定positioned-vector批：preadv01/02、pwritev01/02×两libc，最多4种case。baseline已实证ENOSYS，按[阶段](stages/2026-11-24-positioned-vector-io.md)做主体/退出/资源逐项观察；原始bytes不改。历史不同路径累加不等于同一快照全跑，更不等于平台通过数。

## 2026-11-24 LA64 LTP 核心三项

[LA 首批](stages/2026-11-24-la64-ltp-core.md)：glibc 三项原 ELF 主体 TPASS/exit0，musl 三项越过固定映像地址窗后仍受启动总页数限制，未进 U 态。只复测六个原 ELF，保持正式裁定为空。

## 2026-11-24 LA64 启动页预算

[LA 原六 ELF](stages/2026-11-24-la64-startup-pages.md)的 musl 和 glibc 均主体 TPASS/exit0，原拒绝及四项框架未支持调用保留。未实行正式 LTP 或平台裁定。

## 2026-11-24 LA 单次 ITIMER_REAL

[LA core 复验](stages/2026-11-24-la64-itimer.md)六个原 ELF 仍 TPASS/exit0，两组 getpid01/getppid01 的未知调用从各三次变为仅 227（msync）。保留正式裁定空值。

## 2026-11-24 msync

[LA core 六项](stages/2026-11-24-msync.md)原 ELF 均主体 TPASS/exit0/unknown0。msync 的审计和本轮修复已存证；全量与正式平台裁定仍未运行。

## 2026-11-24 LA wait4 小批

[新增原组六项](stages/2026-11-24-wait4-rusage.md)去掉 wait401/402 的 ENOSYS，两 wait402 主体 TPASS/exit0。wait401/403 的真实 procfs 缺口保留。原 core 六项再次 TPASS/exit0/unknown0，未跑全 LTP 或平台。

## 2026-11-25 LA wait401

[原 wait4 六项复验](stages/2026-11-25-proc-pid-stat.md)使用真实进程状态，两套 wait401 各 3 TPASS/exit0，两套 wait402 继续通过。glibc wait401 本次记录 4 次 clock_nanosleep(115) 未支持；两套 wait403 仍在 tainted 检查处 TBROK。原 core 六项合计 204 TPASS、全 exit0/unknown0。

## 2026-11-25 LA wait401 时钟休眠

[原 wait4 六项复验](stages/2026-11-25-clock-sleep.md)确认 glibc wait401 的相对 1 ms 休眠已实现，未支持调用从 4 次降为 0。两套 wait401/402 均 exit0，两套 wait403 保留 tainted 缺口。原 core 六项保持 exit0/unknown0，共 204 条 TPASS。

## 2026-11-25 原时钟休眠小批

[原 01/02/04 六项](stages/2026-11-25-clock-probe-environment.md)新增 02 的可用时钟采样环境，两个 libc 版本均在 10 ns 分辨率下测得 7 组达标。04 两项继续通过，01 两项保留信号打断与清理缺口。03 需要时间命名空间，未进入本批。

## 2026-11-25 默认终止信号

[原时钟六项复验](stages/2026-11-25-default-termination-signals.md)验证 01 两套越过 SIGTERM 清理，捕获信号和相对休眠剩余时间仍失败，直接变体超时。原 02/04 四个 ELF exit0，原 core 六项 204 TPASS。

## 2026-11-25 捕获 SIGINT

[原时钟六项](stages/2026-11-25-caught-sigint.md)两套 01 各 12 TPASS、2 TCONF、exit0，原 02/04 保持。两个 wait403 和原盘缺分区保持历史口径。

[LA 原 nanosleep 01/02/04](stages/2026-11-25-la-nanosleep.md)六项 exit0、共24 TPASS，含真实 SIGINT/EINTR 与余量误差检查。两套 01 继续保留可选辅助调用记录。

## 2026-11-25 LA 原进程组信号

[kill03/06/08 小批](stages/2026-11-25-empty-ppoll.md)六项 exit0/unknown0。四个组测试的 pause 实际通过零描述符 ppoll 等待，保留同样的组终止和 wait 断言。等待 FD readiness 的 ppoll 仍需实现。

## 2026-11-25 LA 原管道 ppoll

[poll01/02、ppoll01 小批](stages/2026-11-25-pipe-ppoll.md)最终六项 exit0，共 58 TPASS。两套 poll02 的七组原样本通过，保留辅助调用记录与旧超标。原生探针另验证 HUP/EOF、末端引用和信号。

[select02/03/04 小批](stages/2026-11-25-pipe-pselect.md)六项 exit0，共 68 TPASS。libc/原生 pselect6 两种变体均执行，保留其他架构变体 TCONF。原 poll/ppoll 小批六项继续通过。

[pselect01/02/03 小批](stages/2026-11-25-la-pselect.md)纳入 `pipe-pselect` 固定 25 s 清单；基线 `run.4rhUkKtL` 与补充 `proc-stat.c` 双架构边界后的同快照复测 `run.6AejzH6F` 六项全部 `exited=0`、共 `22 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`（`pselect02`/`03` 未知调用 0，`pselect01` 保留可选 `167`/`435`/`179`），同快照下 `select02/03/04`（`run.7rZfkbCF`）与 `poll01/02`/`ppoll01`（`run.N1KzvtVe`）全通过。仅代表服务器子集小批实证，`ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`。

[pipe03/09/12 小批](stages/2026-11-25-pipe-io.md)纳入 `pipe-io` 固定 15 s 清单；基线 `run.DZqqSQWO` 实证 `pipe03`/`09` 通过而两套 `pipe12` 均 `TBROK: fcntl(4,F_GETPIPE_SZ,...) failed: EOPNOTSUPP (95)`；接入 `F_GETPIPE_SZ (1032)`、`FIONREAD (0x541B)` 与探针运行时自动清理 trap 后，同一冻结快照串行完成 `run.Ozt2fCJw`、`run.erztRlrP`（`pipe03`/`09`/`12` ×2 六项全 `exited=0`、`18 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`、`unsupported = 0`）、`run.gby6xQfo`（`poll01/02`/`ppoll01`，`58 TPASS`）、`run.aIdlSU8G`（`select02/03/04`，`68 TPASS`/`60 TCONF`）与 `run.nNXSJUO8`（`pselect01/02/03`，`22 TPASS`），远端运行时临时目录残留 `0`。仍保持 `ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`。

[pipe02/08/11/13 小批](stages/2026-11-25-pipe-sig.md)纳入 `pipe-sig` 固定 15 s 清单；基线 `run.6io3hMlz` 显示 `pipe11` ×2 已 `exited=0`（`140 TPASS`），而 `pipe02` ×2 与 `pipe13` ×2 阻塞于 `futex(98)` `ENOSYS`、`pipe08` ×2 因捕获 `SIGPIPE` 报 `-95 EOPNOTSUPP`；接入 `futex(98)`（`WAIT`/`WAKE`/`WAIT_BITSET`/`WAKE_BITSET` 与 `PRIVATE`/`CLOCK_REALTIME`）及捕获 `SIGPIPE` 信号帧投递后，同一冻结快照串行完成 `run.EQd0dtX4`、`run.EqvDs9FP`（`pipe02`/`08`/`11` ×2 六项全 `exited=0`，`pipe13` ×2 前 3 轮全过 `3 TPASS` 后在第 4 轮 `100` 并发子进程触达既有 `2 MiB` 堆 `vm-metadata=1` 返回 `ENOMEM`，合计 `150 TPASS`、`0 TFAIL`、`2 TBROK`、`unsupported = 0` 且资源平衡）及 `pipe-io`（`run.RQS0M7uL`，`18 TPASS`）、`pipe-poll`（`run.LzQzKVav`，`58 TPASS`）、`pipe-select`（`run.GKKTsmMo`，`68 TPASS`/`60 TCONF`）、`pipe-pselect`（`run.CsmLnGms`，`22 TPASS`）四批回归，远端 `runtime_left=0`。仍保持 `ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`。
