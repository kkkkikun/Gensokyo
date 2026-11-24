# 2026-11-23 进程组与监督者

Codex按用户“继续下一阶段”自主实现、架构审查、服务器验证与文档。HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8；以下均dirty源码归档，非该commit的验证。无新暂存/commit/push/官网提交；保留所有既有未提交成果，不恢复旧AgentHub。

## 目标、实现与边界

前序四项原LTP在setpgid(0,0) ENOSYS停于框架。本阶段交付真实表内PGID/SID、fork继承、setpgid/getpgid/setsid/getsid、组wait及真实sig0/SIGKILL。初始用户进程由现有kernel run/reap continuation的真实supervisor身份启动，继承初始会话；父退出收养与回收均真实执行，不给getppid硬编码1。supervisor在TaskTable单独持有，不占64用户槽，PID/group/session数字从同一分配器分配并保留到最后引用。所有权、代替方案与限制见[设计](../design/job-control.md)。

默认handler/正常异步信号、stop/continue/tty、exec-child EACCES、线程、LA用户/PCI仍缺；除现有同步SIGPIPE外，kill非零仅SIGKILL，其他有效信号明确EOPNOTSUPP且不改目标，不假装交付。known LA NX XFAIL保留。

## 环境与命令

学校服务器固定docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2，guest1GiB/smp1。固定入口remote-native.ps1/remote.sh的job-check、job-boot，以及原ltp-probe/platform-probe。连接信息、原日志和二进制不入Git。

| run | 源码归档SHA256 | 实际结果 |
|---|---|---|
| run.07cc3914 | 2e71fb76ce0a1ad7669acc8035e71c9db512f872a644ab8c236195ac19eee175 | 首轮265宿主、默认/contest双架构Clippy，job/process/shared/ABI/FP及默认双构建通过，task/fetch0 |
| run.d6b60f8a | 77eaaa4d7c14e546d8739c7222f7cb19c051713996e9ec2fda0f141e64b04d2b | 补真实pid_max/阻塞reader反例后266宿主、四Clippy、job/ABI、contest双组入口及disk-suite故障超时恢复、双构建通过，task/fetch0 |
| run.9c0f06be | 5a42314427445213225655433494746af5e3d8584abdca83fe81db7faadf0146 | pid_max后六项进入主体，五项TPASS/exit0；musl getpid01 fork ENOMEM，task/fetch0仅观察器成功 |
| run.3bbb216e | 4cd0c3a3125bb742a5a5da724807904ca1e3add7611d0102a9ece94725614688 | 原盘66尝试62exit0/4非零、资源平衡；原checker两组各28/4，新增getppid，task/fetch0、判定器exit1保留失败 |
| run.a8a3daac | 158ca5ec6dd75df02d78b4487389175a18345775480a59b312e0ab72389f7c89 | 六项原LTP越过setpgid，四项到setup的/proc/sys/kernel/pid_max ENOENT；task/fetch0非LTP全通过 |

job-check命令顺序：make check（host+默认双Clippy）、contest双架构Clippy、job-probe.sh、process-probe.sh、shared-probe.sh、abi-probe.sh、fp-probe.sh、make all。首轮没有因探针/实现错误失败。后续发现真正缺少的“杀死阻塞pipe reader后endpoint释放”反例，补入最终job probe，不用重复原无改动FP检查代替它。

## 直接审查与首轮证据

- TaskTable的PID/PGID/SID、fork/收养/最后引用释放路径；保留组首领reap后ID、跨session拒绝，所有失败检查先于更新。4个新增host测试验证64用户槽、内核身份独立、父子/非子/首领错误、组与SID被成员保留及allocator wrap后的回收。current四字段在单hart/SIE0约定发布，无新增unsafe或asm偏移；608B事件上界保持。
- run.07cc3914/logs/job-probe.6K2rhUdz：真实初始pid2/parent1，组/会话继承、建组/加入/跨session/只读监督者、按组wait、sig0/实际group SIGKILL、自杀不恢复Context全部完成；children6/reaped7、unknown0，frames260931→260931/live0、逐程序heap相等、namespace最终完整heap balanced=true。
- 同probe将阻塞等待者改组，仍等待原先捕获group内的grandchild；真正SIGKILL grandchild后wait完成，不是在每次retry重取新PGID。首领reap后剩余成员仍属于原group，最后reap后group消失。
- process-probe.bOIhXRup：root退出后孤儿真实getppid==初始supervisor而非0，随后无ecall自旋仍被原deadline终止；下一程序继续完成69children/70reaped及63子zombie容量/复用，frame/heap守恒。旧“孤儿parent0”用新的监督者关系断言替换，没有取消孤儿实际执行/超时检查。
- shared-probe.F5sFZVTw、abi-probe.YkQImqfe、fp-probe.391d3N4H均通过；canonical映射/FD，SIGPIPE pending/权限，32FPR/fcsr切换/fork/fault/timeout回收保持。没有把旧阶段日志当本轮回归。
- user_elf proc namespace创建失败原来会遗留已分配root身份，现显式rollback。该分支本轮未做专门全局heap OOM注入，依据实际控制流审查，不称直接运行覆盖。

首轮默认RV SHA4902d9f0d7c25d2c1e7090f11b6b9c01ba64d9c259b77279fe49e7f9b29e0b58，LA ec758294436687fe98a9a96ca3ad70762d41569b5439e8ebfee03d2ac658f1b4；后续proc扩展不是同二进制，需单独登记最终产物。

## 原LTP发现与真实pid_max

run.a8a3daac/logs/ltp-probe.BEMKF4Jc/summary.json：原exit01两libc仍TPASS/exit0（musl unknown0，glibc278一次fallback）；四getpid/getppid已越过setpgid，分别getpid01.c:19/getppid01.c:20 TBROK读取/proc/sys/kernel/pid_max ENOENT。由源码/原日志确认是setup依赖，不依据unknown-last227猜msync为根因。

因此同阶段新增proc/sys/kernel层级与只读pid_max，稳定inode/正确类型/..目录项，真实格式化allocator inclusive MAX_PROCESS_ID+1（exclusive上界32769），支持stat/read/offset/EOF且拒绝修改，非Linux默认值或测试常量。host验证嵌套路径、目录父项、EOF与EROFS，并在真实用户probe打开读取；meminfo原语义保留。

该次临时probe kernel SHAea16962e9b0ff4311e7b8261bd2105ba83e3b8bf16c3dd2baa09719dcc158164，subset盘前后同6bdb9a9c49fa4bf62b51a1fea80b75850c1db346b94989bab4f54dd7b6d48618，integrity[]、六项resource balance=true。原ELF/库字节与128MiB子集FS、/lib原字节别名和临时boot-plan适配沿前阶段；非官网全环境，不重编/修改原case。release pre-20250615/source4b40ee92，资产和完整命令保留各run。

## 最终门与原盘

最终job-boot run.d6b60f8a包含make check（266宿主及默认双Clippy）、contest双Clippy、加强job-probe、ABI、contest-boot、disk-suite和make all，task/fetch0。

- job probe新增真实打开/解析pid_max、read EOF/只读拒绝，末尾杀死已经阻塞的pipe reader，再以SIGPIPE IGN下的write EPIPE证明最后reader端点确实释放，不只靠进程退出状态断言。最终job-probe.BO2hCvg7直接日志children7/reaped8、unknown0、blocked pipe calls2、frames260931→260931/live0，逐程序完整HeapStats相等与namespace最终balanced=true。这里live0只指用户reservation，kernel supervisor仍真实保留在TaskTable直到其Drop。
- contest-boot.Lm3dXNK9：default make all后源适配六例×两个组、原checker、稳定非零supervisor parent、不同初始PID，跳过无关ELF及empty/no disk、双启动检查通过。fixture是记录过的源适配ELF，非原发布盘。
- disk-suite.iHnAOaPf：坏ELF拒绝、真实cause2、用户无ecall/SP0/sleep三超时后继续六个原checker，逐项资源守恒、无/坏盘通过。checker原来固定parent0已改为验证稳定非零父身份、不与user PID冲突，没有删除PID唯一性/实际执行/回收断言。

最后原盘run.3bbb216e/logs/platform-probe.6hxx5SQR：66实际尝试62exit0/4非零，无fault/timeout/reject，66资源记录均平衡，原盘运行前后SHA仍95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8，integrity[]、两个group完整、最终namespace完整heap balanced=true。

本地命令`python -X utf8 scripts/adjudicate-platform-basic.py logs/remote/run.3bbb216e/logs/platform-probe.6hxx5SQR/summary.json tests-artifacts/platform-source-pre-20250615`核对原checker HEAD4b40ee92后裁定，adjudication-900301db/summary.json为musl/glibc各28 passed/4 failed，新增getppid（真实parent1，unknown0）。剩execve/mount/times/umount。裁定器exit1是保留真实失败；不把62exit0计为62通过，不作官网得分。

最终默认RV SHA131f065b3c8033512104bfc3ceccbd66a2141f0126e6690352cc42a4befa6574，LA1fab58e113d1780a1c0a779784dfee979073a82a022e9f4b3061807b49fb02f7；独立计算核对job-boot、最终LTP恢复产物及原盘三run逐字节SHA相同。之后只有文档增补，无新内核逻辑。所有服务器与本地裁定任务已结束，无在途/待恢复任务。没有全LTP/全smoke或LA用户运行。

## 最终六项原LTP实证与未解决失败

run.9c0f06be/logs/ltp-probe.JHLquveH/summary.json及六个case原日志，原输入/环境未改测例；5项输出TPASS并exit0，不是仅启动：

| case | musl | glibc |
|---|---|---|
| exit01 | TPASS、exit0、unknown0 | TPASS、exit0，unknown1（278） |
| getpid01 | getpid01.c:28 TBROK fork ENOMEM12，exit2，passed0/broken1 | 100条TPASS，Summary passed100/failed0/broken0/skipped0/warnings0、exit0，children101/reaped102 |
| getppid01 | TPASS getppid返回真实6，exit0 | TPASS getppid返回真实112，exit0 |

现代框架仍有setitimer103、cleanup227等unknown，glibc另有getrandom278；unknown count/first/last分别musl getpid/getppid=3/103/227，glibc getpid=5/278/227、getppid=4/278/227。没有把这些返回-ENOSYS隐藏、当已实现或抹成0；观察器仍not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false。五项主体TPASS比前轮框架TBROK有进展，不等同正式LTP完整兼容或官网分数。

六case资源均平衡、integrity[]；probe kernel SHA1d507e0a15e9e2ee9eac575982d531da28d1f9dfc5b8ea2909bfcb5877d355c8，subset盘前后7f5c0aaa4399d6b4eee35b671ebdb8e8bdd541d80571613dea4f23a594b26291。

musl getpid的ENOMEM必须保留：框架已fork1个worker（children1/reaped2），worker主体的下一fork失败；不是一开始fork完全不可用，也不是表满EAGAIN。该case的主ELF791880B，存在musl解释器，进程运行时仍位于run_bytes的借用ELF调用链；静态审查看到disk_elf主Vec以及user_elf的Some((image,parsed))解释器Vec跨整个Family调用保留，可能压缩固定2MiB内核堆的余量。OwnedTableStore元数据reserve失败也折叠为PageError::NoFrames，再被fork折叠ENOMEM，因此当前日志还不能区分heap与物理frame不足，不能将“疑似保留ELF缓冲”写成已经实证根因。下一阶段应对fork的signal/FD/data/table分配失败来源和堆峰值做有界诊断、验证装载缓冲生命周期并优化真实所有权；不直接调大上限或按测例名改行为。失败case最终frames260931→260931/live-user0、namespace完整heap守恒，未发现遗留资源。

## 提交草案（未授权）

`feat(task): track sessions and process groups under a kernel supervisor`

正文说明：真实kernel supervisor、PID/PGID/SID保留与fork/收养、组wait快照、sig0/SIGKILL及被杀caller/blocked FD清理、真实pid_max；用实际最终证据及未实现handler/tty/exec/LA用户边界，披露Codex实现/审查/测试/文档，前置模块来源不改写。具体diff/范围未获用户授权，不暂存/commit/push，不捆绑此前全部未提交成果。
