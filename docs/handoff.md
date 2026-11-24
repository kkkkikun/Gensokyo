# 跨工具交接检查点

最后更新：2026-11-23，Codex。进程组/会话、真实kernel supervisor/收养、组wait、sig0/SIGKILL和真实只读pid_max阶段已完成；最终门、六项原LTP、原basic盘及原checker都已收齐。无运行中服务器任务/本地进程/定时器，停在安全检查点。下一轮优先诊断musl getpid01的fork ENOMEM与装载缓冲生命周期。

## 接手与交回协议

1. 使用同一工作树：WSL `/home/kikun/Competition/core/Gensokyo`；Windows `\\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。先读根 AGENTS.md，再读本文件、最新阶段与相关设计；核对 git status、HEAD、实际diff（含未跟踪文件），区分本次交接后新增的改动。不要只clone远程：大量最新成果尚未提交。
2. 用户已经授权自主实现、调试、服务器测试与文档维护；不依赖MiniMax。不要恢复旧AgentHub/heartbeat、创建新的委派目标或重新索取已有实现授权。Git提交仍逐次授权：本轮新改动没有commit/push许可，禁止擅自暂存、提交、推送、改写历史或提交比赛平台。原候选发布授权不自动延伸。
3. 一次只有一个工具写工作树；接手时先确认没有另一方仍执行的工作。进度说明写清正在做什么，保留所有已有改动，不reset、stash、清理未知文件或覆盖未读成果。若发现本文件之后有新改动，先审查，而不是恢复到本文件描述的旧状态。
4. 每完成可验证阶段，就更新设计、debug-log、AI使用、来源与阶段索引，并同步更新本文件的检查点。不要等额度耗尽才写。没有改动/新问题时不重复无关回归；单失败→相关机制→核心→里程碑，不每次全跑LTP。
5. 切出前停在安全边界：不再启动新任务；收齐正在运行任务的真实结果。若必须带着任务交接，写清工具/进程ID、原run ID、最后输出、如何只观察原任务，不能重复启动或把未完成说成完成。不能因聊天结束删除证据。
6. 交回时更新下列动态区，并给用户一小段提示词指向本文件。区分亲自观察、上一执行者报告与未验证推断；不将AI工作描述为开发者独立掌握。新接手者继续承担架构、错误/回收、实际证据与文档兜底。

## 当前动态检查点

### 代码、权限与贡献

- main，HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8，暂存区为空。大量既有和本轮修改/未跟踪成果未提交。没有新commit/push/平台提交授权，不自动暂存/改写历史/发布；不要只clone远程、reset/stash/清理未知文件。
- 自主实现/服务器验证已获用户授权，不依赖MiniMax，不恢复旧AgentHub/heartbeat。单一工具写工作树；原分页/堆、RAMFS/root/pipe、Antigravity FP/ABI/信号与Codex ownership-fd/shared-vm成果均保留，不能改写贡献归属。
- 本阶段Codex修改task/mod.rs和current.rs（PID/parent/group/session/监督者）、process.rs/syscall.rs/user.rs/RV trap（Process事件/组wait/kill）、user_elf.rs（监督者root与proc创建失败回滚）、fs/procfs.rs/vfs.rs（真实pid_max层级），新增job-control.c/job-probe.sh/check-job-probe.py，修订process孤儿反例、bootstrap父身份checkers、两个固定运行器任务与全部文档。没有更换工具执行者或内核架构。

### 本轮已验收机制

- 真实setpgid/getpgid/getsid/setsid与fork继承、父/子/非子/跨session/首领错误，更新前全部验证。PID分配同时保留仍被成员引用的PGID/SID，首领reap后不会错误复用其数字，最后成员消失才释放。
- TaskTable单列真实kernel supervisor身份，代表已有启动/收养/reap continuation，持有初始会话，分配器分配PID且与表同寿命；用户root是其被启动子进程，孤儿真实收养并由Family回收。没有用户init ELF或假常量父PID。监督者无U VM/FD/context，不占64用户执行/身份槽、不能被user exit/SIGKILL/改组；live_count/日志live0明确只计用户reservation，非所有系统身份均消失。
- 组wait支持pid0调用时捕获的PGID、负group selector及原正pid/-1，保留WNOHANG、EFAULT消费zombie等旧规则。反例在等待期间让父为等待者改组，仍正确等待原组grandchild。
- kill129支持sig0存在性与真实不可屏蔽SIGKILL9，正pid/0/负group/-1选择；目标集合先固定，kernel root上清VM/FD/thread/signals，zombie等reap。自杀不重装保存的Context；杀死阻塞pipe reader后最后端点真实释放。其他有效非零kill信号EOPNOTSUPP且无状态变化，不伪造handler/SIGTERM/stop/continue。
- /proc/sys/kernel/pid_max真实来自inclusive MAX_PROCESS_ID+1的exclusive上界（当前32769），不是Linux默认值或测例常量；新增sys/kernel目录、稳定inode、正确类型/..及只读stat/read/offset/EOF。meminfo仍为原FramePool快照。
- 原MAP_SHARED canonical RAM页、lease/fork/FD一致性与显式EOF长度锁EBUSY保持；无shared-anonymous/动态EOF撤销/磁盘写回。原immutable root身份、chown/chmod/fcntl、完整FP保存及有限SIGPIPE pending保持。无CLONE_VM/futex/exec/完整信号/tty。LA仅构建/公共算法，无用户/PCI；known NX XFAIL不变。

### 最新实际结果与未解决失败

- 原始pre-20250615 RV盘匹配原checker：musl/glibc各28通过/4失败，较上一阶段27/5新增getppid（真实supervisor父身份）；剩execve/mount/times/umount。不是官网分数；旧源适配全basic记录未重跑，不混用旧24/7/1。
- 最终266宿主、默认/contest双架构Clippy、加强job/ABI、contest双组入口、disk-suite坏ELF/真实fault/三超时后恢复、默认双构建通过。前一门process（含63子容量/孤儿实际执行超时）、shared、FP均通过，版本与门分开记录。
- 最终六项原LTP：exit01×两libc、getppid01×两libc、glibc getpid01共五项实际TPASS并exit0；glibc getpid01 Summary passed100/failed0/broken0/children101/reaped102。musl getpid01已进主体，但getpid01.c:28 fork ENOMEM12，Summary broken1/children1/reaped2，资源全部回收。不能称六项全通过。
- 现代框架保留setitimer103/cleanup227等unknown，glibc另有getrandom278。观察器仍not_adjudicated、ltp_pass_count=null、platform_score_confirmed=false；主体TPASS不等于完整ABI/平台成绩。
- musl ENOMEM尚未确诊：静态看到disk_elf主ELF Vec与user_elf解释器Some((image,parsed))跨Family执行保留；791880B主ELF+musl解释器可能挤压固定2MiB堆。PageTable元数据reserve也映为NoFrames再折叠ENOMEM，当前日志不能区分kernel heap/物理frame/FD或signal clone路径。不能把假设写成已确认根因；不调大常量或按case名绕过。

### 关键证据（dirty源码归档，不是commit）

详见design/job-control.md与stages/2026-11-23-job-control.md。全部run、原日志/产物保留忽略logs/remote，不清理。

| run | 源码归档SHA256 | 结果 |
|---|---|---|
| run.07cc3914 | 2e71fb76ce0a1ad7669acc8035e71c9db512f872a644ab8c236195ac19eee175 | 首轮265host、四Clippy、job/process/shared/ABI/FP、双构建，task/fetch0 |
| run.a8a3daac | 158ca5ec6dd75df02d78b4487389175a18345775480a59b312e0ab72389f7c89 | 原六LTP越过setpgid，四项pid_max ENOENT，保留该框架失败 |
| run.d6b60f8a | 77eaaa4d7c14e546d8739c7222f7cb19c051713996e9ec2fda0f141e64b04d2b | 最终266/四Clippy，加强job/ABI/bootstrap/disk故障超时门，task/fetch0 |
| run.9c0f06be | 5a42314427445213225655433494746af5e3d8584abdca83fe81db7faadf0146 | logs/ltp-probe.JHLquveH五项TPASS/一项ENOMEM，integrity[]，六项平衡，task/fetch0只是收集成功 |
| run.3bbb216e | 4cd0c3a3125bb742a5a5da724807904ca1e3add7611d0102a9ece94725614688 | logs/platform-probe.6hxx5SQR，66尝试62exit0/4非零；adjudication-900301db原checker各28/4，判定器exit1保留失败，task/fetch0 |

- 最终默认RV SHA131f065b3c8033512104bfc3ceccbd66a2141f0126e6690352cc42a4befa6574，LA1fab58e113d1780a1c0a779784dfee979073a82a022e9f4b3061807b49fb02f7；job-boot/最终LTP恢复产物/原盘三run独立计算SHA完全相同。之后仅更新文档。
- 最终LTP真正被测probe SHA1d507e0a15e9e2ee9eac575982d531da28d1f9dfc5b8ea2909bfcb5877d355c8；subset盘前后7f5c0aaa4399d6b4eee35b671ebdb8e8bdd541d80571613dea4f23a594b26291。临时probe计划/原库字节别名保持前阶段方式，非官网全环境。
- 原压缩资产2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087，原4GiB盘95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8，运行前后不变；原source/checker HEAD4b40ee92e8b594fb20e3957ebc2f79ad43aca538。
- job-probe.BO2hCvg7：children7/reaped8、unknown0、blocked pipe calls2，frames260931→260931/user-live0、逐程序完整HeapStats与namespace最终相等；关键marker/原日志已亲自核对。
- 旧logs/officer是更早19基线导出且hash不全，不能当当前28分或当前官网结果。前共享阶段/FP/ownership证据仍在原阶段文档，不覆盖。

### 下一聚焦阶段与验收条件

1. 先读本阶段设计/实证并核对当前diff及交接后的新修改；没有在途任务，不能重复启动已结束run或重新从MAP_SHARED/setpgid开始。
2. 定位musl getpid01主体的fork ENOMEM。先区分signal/FD clone、用户data frame、page-table frame和元数据heap分配失败，记录有界heap峰值/源快照；不在trap里分配/格式化，不把PageError::NoFrames一概当物理RAM耗尽。
3. 优先审查ELF/解释器已复制到UserAddressSpace后的输入buffer生命周期；当前run_bytes借用主Vec、解释器Vec跨整个Family，可能需分离prepare/run或显式拥有型输入以安全提前释放。必须证明地址/auxv/解释器/入口/用户copy不再借用原字节，不能unsafe擦生命周期或仅增加2MiB常量。COW不是未经测量的默认补丁。
4. 用小反例验证并复跑失败的musl getpid01及同六项，相关fork/ELF/FP/资源门按实际变更选择，不每次全LTP。框架unknown103/227、glibc278另立明确阶段；之后扩展有分组/失败选择的LTP覆盖，而不是只反复这六项。LA用户/PCI仍须单独主线。
5. 每阶段同步设计/debug/AI/来源/索引/本检查点，保留失败。无commit授权不阻断实现；本轮Conventional Commit草案在阶段记录，具体提交范围待用户逐次确认，不捆绑既有全部dirty成果。

### 运行器与服务器约束

固定学校镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2；guest1GiB/smp1、RV MMIO/LA PCI。既有config/remote.env和WSL SSH复用，不打印凭据或Xshell认证，不安装/拉镜像/改全局环境/清理证据。

remote-native.ps1/remote.sh已登记job-check/job-boot；LTP/原盘仍native固定入口，-AssetRun run.adadeec1只复用已核验原资产，-RecoverRun只观察/取回原结果。临时私有runner lease均清除。所有任务结束，无恢复门槛或待人工输入；只有新Git/平台发布仍需具体范围授权。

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
