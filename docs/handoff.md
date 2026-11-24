# 跨工具实时检查点

最后更新：2026-11-23，Codex本轮进行中。NOFILE机制与275host/四Clippy/相关探针通过，原getrandom04两libc已TPASS，random十项也全主体TPASS/exit0。当前core六项任务run.5386a6b3（exec session89817）待收齐，不重复启动；下方原getrandom记录是上一安全检查点，待本轮全部结果后更新。

## 接手规则与权限

- 同一工作树WSL /home/kikun/Competition/core/Gensokyo（Windows \wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo）。先读AGENTS、本文件、最新阶段及相关设计，核对HEAD、git status和实际diff（含未跟踪文件）及交接后的新变动；不要只clone远程。
- main，HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8，暂存区为空，大量历史及本轮成果未提交。禁止reset/stash/clean/覆盖未知文件，保留vendor/隐藏输入备份/分页堆/FP与其他工具成果。
- 用户授权自主实现、定位、修复、服务器验证与文档；不依赖MiniMax，不恢复旧AgentHub/heartbeat或新建委派目标。一次只有一个工具写工作树，服务器任务串行；本轮无需重新请求已有实现授权。
- 未获本阶段具体Git/平台授权：不git add/commit/push/改写历史/提交平台。旧发布许可不自动延伸。未提交不阻断实现，保留可审阅diff和Conventional Commit草案，不git add .。
- 每阶段维护设计、debug、AI使用、来源、索引及本文件。失败/unknown/XFAIL保留，不把dirty归档或旧HEAD当已提交被测版本，不把源码自测/TPASS/exit0当官网分数，不改写AI贡献为开发者独立掌握。
- 切出前收齐运行任务。若必须带任务切出，记原run/session与只观察方法，不重复启动或因结果不确定新发替代。无在途时明确写无，文档改动不重复无关内核检查。

## 前序接手复审（保留贡献）

Antigravity完成[ELF生命周期](stages/2026-11-23-elf-lifetime.md)：诊断vm-metadata1，释放原main/PT_INTERP Vec后再入Family，36并发子反例及原六LTP全主体TPASS。Codex已实际审查Program只含owned Vec/标量、映射/auxv/stack与错误RAII、PreparedImage只有Space+入口，六最终run默认产物SHA全部d01a7b2…/72760cc…，亲读dbecaa2c失败水位与f3886909修后峰值。未把Antigravity工作写成自己实现。

此前ownership-fd/shared-vm/job-control/FP/ABI/root/pipe成果继续保留；阶段记录是历史证据，不因本轮更新删除。旧logs/officer是更早平台导出且hash不全，不能当当前分数。

## 本轮完成的机制与实际修改

- 新kernel/src/random_io.rs为bounded getrandom策略，复用entropy::SOURCE单一trusted boot ChaCha流。所有进程/AT_RANDOM同流，fork不复制generator；全局守卫无state引用跨user slice，key/随机字节不写日志，没有弱熵fallback。
- syscall278经既有Thread事件退回kernel root服务；process.rs新增RandomWaiting，只存request/context，Source/Memory borrow已结束。NONBLOCK无seed EAGAIN，普通请求真实等待且SIGKILL/原Family绝对deadline清理；未初始化INSECURE明确EOPNOTSUPP，不假造低质量输出。ready支持合法0/1/2/3/4/5，RANDOM+INSECURE与未知flags EINVAL。
- 最多256B固定scratch、小读有效地址完整/大读短读；逻辑窗口和溢出先检查，按页验证与copy。首段坏地址EFAULT，后段fault返回已写前缀；scratch volatile擦除、copy失败不回退流。不存在/dev/random/运行时reseed/完整Linux熵池或全信号声明。
- random.rs先检查fill总剩余容量，counter末尾拒绝时buffer/state不变；任意syscall长度不会破坏后续startup16B原子性。新增最后block剩15B拒绝16B后仍可取15B反例，保持RFC向量。
- 新tests/user/random.c、random-probe.sh/check-random-probe.py：flags/内存/partial/fork/128FD占满仍随机读；无seed DTB真实ready=false、阻塞child被SIGKILL、独立root预算超时后下一程序继续。run.sh新增可选QEMU_DTB，仅probe使用，默认参数不变；FDT辅助脚本擦除/rename rng-seed，不输出seed。
- 新tests/regression/ltp-profiles.json和ltp-profile.py，固定core三项/random五项，小批有界、记录manifest SHA。report按selection.json列NOT_RUN，重复/未选程序integrity error，原ELF/库未改；legacy记录仍默认core。新增native/WSL的random-check和ltp-random固定任务，native资产白名单同步。
- 同步startup/design/阶段/debug/AI/来源/索引/README/roadmap/LTP计划；修正user_elf过时“无parent”注释。未修改前序生命周期实现、堆常数或引入新依赖。

## 最新实证（未提交源码快照）

| run | 源码归档SHA256 | 结果 |
|---|---|---|
| run.6ce9e794 | e491e59fc5005d252fe78c4cca103fdd6572a5b34974fea7be943fcd4ee12bbc | 新random profile旧kernel基线：01–03两libc TCONF278，05 errno TFAIL，04 NOFILE setup TBROK。默认RV仍前序d01a7b2…，未换实现 |
| run.0d4e1ae0 | b7298033e2e6de4fb81239a6681ae9f04fb82c54290406fa1b7100b53067e979 | 271host、默认/contest双Clippy、random/ABI+ELF-lifetime/job/FP、双构建，task/fetch0 |
| run.4edfd89c | 81b770d015ec3df7fc9b6991533744081280bb7b7637f5c134fb8ec45e241893 | logs/ltp-probe.Cg0fYr1n，十原random ELF中8项主体TPASS/exit0（38条TPASS），04两libc仍setrlimit NOFILE EPERM，全部资源平衡/integrity[] |
| run.ad99915c | f29f3c5c274512d6977920ab58e63e173d30f3a4b96d0026e938966bd46fcddb | logs/ltp-probe.WziHeUmO，core六项继续exit0/主体TPASS，两getpid各100，glibc278回退消失，两exit均unknown0 |
| run.e0befe20 | 0e16187a3a6101444e68e92c1f3638483d2a9b803cd3a3b5cdc0bf689abea838 | logs/platform-probe.wyLffOaZ，66尝试62exit0/4非零，原checker adjudication-c42daa0c两组各28/4保持，判定器exit1保留失败；task/fetch0 |

- 默认RV SHA005bff80b644787afb51a48ba9435ceaf544fb3f18b0210a93dd69082e3f3bfa，LA2f9d8e4a232a027f15d661948c8c33b4b11baf791bb741bbd64a2798d060cfea；四run独立计算完全相同，之后仅文档改动。
- random真正被测probe SHA83ce9c237ff20a0ec2aaf3ef612ccca2358e90b6659c9cb7d0701705414c756d，subset盘前后afd1cdb2f2439aa81d6331b1a49c4b9ff47f58855bb25e187002dcf1a233c0e5。不要与恢复默认产物混用。
- random-probe.I5ToKAQH seeded/unseeded原串口、sanitize DTB/输入SHA齐备；真实ready=false，child wait9、b_wait原deadline51580825/observed51580849超时，随后c_after继续，四程序frame/user PID/heap与namespace最终守恒。ABI nFTWkIa7的953896B ELF/36子仍peak1075824、before-family-free2073056；job rYj5r4zX/FP MfR6R1qG通过。
- Linux本地Python29项全通过，logs/getrandom-regression.log；先前Windows29里3个平台skip不混作通过。初次扩展native ValidateSet漏引号导致本地解析失败，尚未执行运输/生成远端run；已修正，失败如实记在阶段文档。
- 原LTP16项是两个profile合计：14个ELF主体TPASS/exit0，2个random04仍setup TBROK。现代框架仍unknown3/first103/last227，未实现setitimer/cleanup未隐藏；not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false，不是正式LTP/官网成绩。
- 原basic两组各28/32，无回退；剩execve/mount/times/umount。原压缩资产2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087、4GiB盘95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8，原source/checker HEAD4b40ee92e8b594fb20e3957ebc2f79ad43aca538，实际前后盘SHA不变，66资源记录平衡，最终namespace完整HeapStats相等。
- 本轮没有全LTP/全smoke/LA用户运行。LA公共库/默认构建通过，用户态/PCI、CLONE_VM、exec、全handler/rt_sigreturn等仍缺，known LA NX XFAIL旧证据保留。

## 建议下一聚焦机制

按实际日志优先考虑每进程NOFILE软/硬限制：getrandom04两libc已实际因setrlimit(7,new_soft3) EPERM停住。应存真实limit、fork复制、prlimit/getrlimit读写与指针/权限错误、FD新分配/dup/pipe atomic preflight都遵守soft bound，已有高FD不强行关闭，不能只让setrlimit空返0。实现后先自有正反例再random profile，保留所有其他resource与unknown边界；不因它过门就宣称完整rlimit。

也可根据basic/平台路线选择execve等剩四项，先做具体设计与失败回滚/FD CLOEXEC/信号/组会话状态审查；不能跳过exec-child EACCES与完整上下文/地址空间替换。LA用户/PCI仍需单独主线，不无限只补同六LTP。

## 服务器与切回

固定镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58；8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2，guest1GiB/smp1，RV MMIO/LA PCI。既有config/remote.env/WSL SSH复用，不打印凭据、个人连接参数、另提取Xshell认证、不安装/拉镜像/改全局环境/清证据。

Windows临时native runner必须给实际UNC -ProjectPath；ltp-random/ltp-probe/platform-probe用-AssetRun run.adadeec1仅复用已校验资产。-RecoverRun只观察/取回指定原run，不能重复不确定任务。所有新任务现已结束，临时lease均清除；无待恢复/人工输入。

切出时更新本文件、收齐任务并给一句指向本文件的接手提示；切回时先查交接后diff和真实证据，不重新从已完成阶段开始。Conventional Commit草案在最新阶段记录，尚未授权执行。
