# 跨工具交接检查点

最后更新：2026-11-23，Codex。已完成对Antigravity的FP/ABI实际代码与证据复审，修复SIGPIPE pending边界，并完成真实所有权/权限与基础fcntl阶段。所有服务器任务均已结束并取回；当前没有构建、测试、后台任务或定时器在运行。停在可继续/交回的安全检查点，尚未开始MAP_SHARED实现。

## 接手与交回协议

1. 使用同一工作树：WSL `/home/kikun/Competition/core/Gensokyo`；Windows `\\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。先读根 AGENTS.md，再读本文件、最新阶段与相关设计；核对 git status、HEAD、实际diff（含未跟踪文件），区分本次交接后新增的改动。不要只clone远程：大量最新成果尚未提交。
2. 用户已经授权自主实现、调试、服务器测试与文档维护；不依赖MiniMax。不要恢复旧AgentHub/heartbeat、创建新的委派目标或重新索取已有实现授权。Git提交仍逐次授权：本轮新改动没有commit/push许可，禁止擅自暂存、提交、推送、改写历史或提交比赛平台。原候选发布授权不自动延伸。
3. 一次只有一个工具写工作树；接手时先确认没有另一方仍执行的工作。进度说明写清正在做什么，保留所有已有改动，不reset、stash、清理未知文件或覆盖未读成果。若发现本文件之后有新改动，先审查，而不是恢复到本文件描述的旧状态。
4. 每完成可验证阶段，就更新设计、debug-log、AI使用、来源与阶段索引，并同步更新本文件的检查点。不要等额度耗尽才写。没有改动/新问题时不重复无关回归；单失败→相关机制→核心→里程碑，不每次全跑LTP。
5. 切出前停在安全边界：不再启动新任务；收齐正在运行任务的真实结果。若必须带着任务交接，写清工具/进程ID、原run ID、最后输出、如何只观察原任务，不能重复启动或把未完成说成完成。不能因聊天结束删除证据。
6. 交回时更新下列动态区，并给用户一小段提示词指向本文件。区分亲自观察、上一执行者报告与未验证推断；不将AI工作描述为开发者独立掌握。新接手者继续承担架构、错误/回收、实际证据与文档兜底。

## 当前动态检查点

### 代码、权限与贡献

- 分支main，HEAD仍为0b3a76ab3c44ed50772bc764e69a880fef6eaae8。暂存区为空，大量修改/未跟踪成果仍未提交；没有新commit/push或官网提交。切勿只clone远程、reset或清理未知文件。
- 先前Codex的RAMFS/VFS/root/pipe和Antigravity的FP/ABI/proc/信号登记等成果保留。Antigravity阶段见docs/stages/2026-11-22-fp-context.md和2026-11-23-abi-compat.md；本轮Codex增量见docs/design/ownership-fd.md和docs/stages/2026-11-23-ownership-fd.md，不能将其他工具贡献改写为自己或开发者独立完成。
- 本轮涉及task/signal.rs、process.rs（pending纠正）、task/mod.rs和syscall.rs（真实root身份及6参数FileRequest）、file.rs/fd.rs（chown/chmod/fcntl）、fs/ramfs.rs及vfs/overlay/procfs转发、用户probe和固定运行器任务、文档。所有既有未跟踪vendor/config隐藏备份与文件仍须保留。
- 当前只有不可变root调用方凭据，无setuid/setgid。文件uid/gid/mode独立可变。lower ext4/proc保持只读，原测试盘没有写入。

### 已核对的前序成果与本轮纠正

- 直接审阅FP的32个F寄存器/fcsr、offset/layout、trap/entry/return/scrub、fork、16KiB trap栈与unsafe前提，核对实际FP/ABI测试日志、原LTP输出和默认产物SHA。Antigravity旧默认RV SHA为b5b8b32f8a03ba5503960557d08b46a71568327a83e3c9fdaa4c74a10d0dd117，已独立计算确认；没有复写其代码或把文档成功断言当完整兼容证明。
- 发现blocked SIGPIPE原来直接EPIPE但未保留pending。已补排队、IGN丢弃、fork不继承pending、解除屏蔽后的默认终止；caught handler没有信号帧时，真实触发/解除屏蔽明确EOPNOTSUPP并保留状态，不假装交付或静默按默认杀死。sigaction候选表先成功copyout再发布。仍无完整handler/rt_sigreturn/异步信号和SIGCHLD自动回收语义。
- proc文本/Node内联，但路径lookup有fallible Vec；旧“零per-lookup分配”表述已纠正。meminfo是程序族初始化时FramePool快照，不是实时宿主统计。
- 新增174–177 getuid/euid/gid/egid；真实RAM fchown/fchownat、fchmod/fchmodat；fd-local CLOEXEC、共享APPEND/NONBLOCK、最低fd复制等fcntl子集。fchownat第5参数已由完整6参数文件事件承载，最大事件断言及FP布局保持。未支持的fcntl锁/ASYNC/DIRECT/NOATIME、console/pipe改owner等明确拒绝。

### 最新实证与限制

- 默认原始发布盘RV musl/glibc两个basic组仍各25通过/6失败/1用户fault，无退化；失败execve/getppid/mount/munmap/times/umount，mmap fault。源适配夹具本轮没有重跑（其最近记录为此前24/7/1），不混用。不是官网分数。
- 最终ownership-check：258宿主、默认/contest双架构Clippy、实际owner/ABI/pipe/FD/FP探针、默认双构建通过。ABI反例child7/reaped8、unknown0，owner child1/reaped2；页/任务逐程序守恒，FS持有量在整个namespace Drop后完整heap守恒。没有重跑全smoke或全LTP，不借旧检查当本轮验证。
- 同六项原始LTP（exit01/getpid01/getppid01 x musl/glibc）的最终小批：两exit01继续TPASS/exit0；musl unknown0，glibc保留getrandom278一次回退。四getpid/getppid已越过chown/chmod，停在tst_test.c:120的4096B、fd3、MAP_SHARED结果区EOPNOTSUPP。观察器仍not_adjudicated、ltp_pass_count=null，不作正式LTP/官网计分。
- LA仅默认构建/公共库，仍无LA用户/PCI链；known LA NX XFAIL保留。无CLONE_VM/futex、exec、MAP_SHARED、原文件copy-up/磁盘写回、完整权限/信号系统。getrandom278尚未实现，不用固定字节代替熵。

### 关键最新证据（未提交源码快照）

完整命令、源码归档SHA、实际日志与否定过程优先读docs/stages/2026-11-23-ownership-fd.md：

- run.85e67f89，归档199779b8706fac772c03373e06d56011a6e1259dc6e182d6fef090f953ed06e7：先修pending的完整abi-check含FP/process通过。
- run.a7ac9d92：258宿主过后Clippy拒绝冗余Metadata struct update；失败保留，未进入用户probe。修复后run.bffb5bca通过owner/ABI/pipe/FD。
- run.85f416ae：首次新LTP已越过chown，四项在chmod53 TBROK；不是测试主体失败。
- run.49153afd，归档31943de1a0e6f1db482470b21cd9dc67e5e99897088e31bc5949de8c8c97bcf8：最终完整258门、双Clippy、owner/ABI/pipe/FD/FP、双构建，logs/ownership-probe.8PxtqUnt及abi-probe.iKbdnMfV。
- run.54275bc0，归档00e2694e62f3c2cdf3c2eab1851c3989a021c14be85a2a8e80eddb1756c12a03：logs/ltp-probe.tyfBJdXa/summary.json，六个原ELF及完整消息/配置/SHA/实际kernel-rv.probe。四项在MAP_SHARED；原case源码和库未改。
- run.e240d2e7，归档a8bf4ca1ee25332ea4d3741229fdd62d5bdb57ff68d660893b1d91f07281ccdb：logs/platform-probe.Bc5qR1dx/adjudication-f3f7a335/summary.json，两组25/6/1。原盘SHA仍95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8。
- 最新默认RV SHA04b437a72b2fb47c3d19b5a57acc1dd707fbda3c6b23f42cf0ff3fb7a6d6a107，完整门/恢复产物/原盘门独立比较相同；LA构建SHAaf6694966d6d20735174618ae9485f7632aad0038fc651cb8c5887ae04708344。
- LTP临时配置被测probe SHA7b2ed936a9f846452aad0a1cc0a5b9f3655306be7e47c9e93f683ac19f5b4c41，与恢复后的默认kernel不同；不能混用。早期/保留失败详见各阶段，不能清掉。

### 建议下一聚焦阶段：真实MAP_SHARED

先读docs/design/vm.md、root-namespace.md和ownership-fd.md，以及kernel/src/mm/{user.rs,owned.rs}、file.rs::memory、process.rs::fork和RAM文件backend。

当前4个新框架LTP的共享结果区是fd3、4096B文件映射。必须设计真实backing/frame共同所有权、fork继承、跨进程写入可见、解除映射/最后关闭释放、错误事务、EOF/截断边界；不能把MAP_SHARED当MAP_PRIVATE复制来“过测”。先用自有双进程共享/私有对照、失败/回收反例验证，再同六项LTP，最后相关核心/原盘里程碑。还没有进行中的实现，不要假定存在半成品。

后续可能遇到/proc/sys/kernel/pid_max（应来自真实PID分配上界/正确边界含义）、getrandom、真实初始父进程、exec等；以新日志决定，不预填测试常量。LA用户/PCI仍是并列主线。标准caught信号交付尚缺，应保留明确拒绝而不是成功假象。

### 运行器与服务器约束

- 构建/QEMU继续用既有学校服务器固定镜像，不无关安装/拉镜像/改全局环境、不特权、不删除证据。私有config/remote.env与现有WSL SSH复用，不打印连接参数、密钥或凭据，不另提取Xshell认证。
- 镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58；8CPU/16GiB/离线/非特权，nightly-2025-05-20，QEMU10.0.2。官网已给的RV/LA实际命令均1GiB/smp1，RV MMIO、LA PCI。不要擅改SMP或声称多核支持。
- 固定任务用scripts/remote-native.ps1或WSL scripts/remote.sh；ownership-check两者均登记。LTP/原盘资产入口继续用native runner的ltp-probe或platform-probe，-AssetRun run.adadeec1仅复用已校验原资产，不是重播旧任务。-RecoverRun只观察/取回原结果；结果不确定不得新启同任务替代。
- LTP是记录过的子集FS/库别名/临时boot-plan，不是官网全环境；保留probe配置与实际kernel哈希，结束恢复默认配置与双产物。日常只跑相关小批，不全LTP。only-doc改动只查文档，不重复无关内核回归。
- 用户仍保留每次具体Git/平台发布控制。此前一次发布许可不覆盖新改动；不要git add .，无授权不commit/push/改写历史。无在途任务，可直接进行下一阶段的独立设计/实现/验证。

## 下一次交回时必须更新的字段

请按事实覆盖上面的动态检查点，旧阶段证据放入独立阶段文档保留；至少写：

- 最后工具/日期、当前HEAD/分支、dirty/暂存状态、本轮修改与未跟踪文件；是否有明确范围授权的commit/push及其实际结果。
- 已完成机制、实际diff/关键调用路径审查、设计取舍、不变量、错误/回收/unsafe与双架构边界。
- 每次有效run ID、源码归档SHA、实际命令/配置/镜像、通过/失败/超时/未运行及完整日志；区分组件/源夹具/原始盘/官网和LTP启动/主体结果。
- 仍存在的失败/否定结论、尝试过但未采纳的方法，下一件聚焦任务及其验收条件。
- 进行中的进程或远程任务和只观察方法；若没有，明确“无”。没有执行过的事项不能填已验证。
- 同步更新docs/design、debug-log、ai-usage、references和documentation索引；不得改写上游/其他工具贡献为自己或开发者独立完成。

给用户的回传短句可以统一为：

> 请在同一Gensokyo工作树继续。先读AGENTS.md和docs/handoff.md，核对当前diff及交接后的新变动，再接续其中下一阶段。不要回滚未提交成果，不自动commit/push，不重复启动已进行的远程任务。此次交接后的补充：〔填写本轮实际结果或必须由用户处理的事项〕。
