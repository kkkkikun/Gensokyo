# 有界进程组、会话与内核监督者

2026-11-25 增量见[默认终止信号](default-termination-signals.md)。SIGINT/SIGTERM 现通过真实进程动作和 mask 处理，捕获动作仍需信号帧。下文为进程组初版记录。

2026-11-23，Codex。问题来自真实 LTP 框架 setpgid(0,0) ENOSYS；本设计不识别程序名，不以返回成功替代归属状态。测试与源码快照见同日 job-control 阶段记录。

## 选择与不变量

TaskTable 统一持有 PID、parent、PGID、SID，Family 仍独占 Space/Context/Files/SignalState。另一个独立全局组表会重复维护生命周期，当前最多64个用户身份直接扫描即可；这避免可失败的组对象分配，不承诺大规模性能。组/会话由成员记录保留，即使首领已退出并被reap；PID分配扫描同时排除PID/PGID/SID引用，最后引用消失才允许数字复用。

每个初始用户程序不能被简单标成会话首领，否则Linux规则要求setpgid(0,0)失败。实际启动与回收循环现通过spawn_supervised持有一个单独kernel supervisor身份：按同一PID分配器分配，表内长期保留，拥有初始group/session，初始用户程序是其真实被启动子进程。它没有U地址空间、用户FD或挂起用户Context，是已有kernel run/reap continuation的身份，不是假设另一个用户init程序已存在，也不为getppid写常量。

监督者与TaskTable同寿命，独立于64个用户身份/执行槽；live_count明确是用户reservation（含zombie），不是整个内核所有进程数。内核监督者不执行用户程序，不可被用户exit/setpgid/SIGKILL撤销。父退出即将子女收养给监督者，同时保留group/session；Family的真实回收循环reap这些zombie。仍存活的孤儿执行到结束或同一族绝对预算到期，清理后才进入下一独立ELF，没有跨程序遗留VM/FD。

current身份缓存发布PID/parent/group/session四字段，仅单hart、SIE0串行发布/读取使其一致；原子操作本身不是多核快照方案。每次U入口重新从表发布，故收养与改组后下次切片可见。

## 支持与错误

- setpgid154只改自己/直接子进程；pid0为调用者、pgid0为target PID；负pgid EINVAL，缺失/非子target ESRCH，跨session/不存在的其他group/session首领 EPERM。root凭据不绕过这些约束。当前无exec，所以child-after-exec EACCES尚无触发条件；实现exec时必须补该状态。
- getpgid155、getsid156读取真实表，pid0调用者，pid_t按i32截断，缺失ESRCH。setsid157拒绝已有group首领/会话首领，否则实际同时更新SID/PGID为自己PID。没有tty，所以无控制终端迁移/前台组/job-control stop协议。
- wait4支持pid0的调用时PGID、负group selector及原pid/-1。调用时捕获PGID，重试时按子进程当前归属筛选；不能每次重取等待者PGID，因为其父进程能在等待期间为它改组。仍只options0/WNOHANG，状态写回失败消费zombie，rusage拒绝策略保留。
- kill129当前支持sig0的存在/权限检查、SIGKILL9的真实不可屏蔽终止；pid正/0/小于-1分别选进程/调用者组/指定组，-1排除调用者和kernel supervisor。选择集合在任何stop前固定，内核root上逐项stop，释放VM/FD/thread/signal并保留可等待zombie。杀死调用者不能重装刚保存的Context。zombie存在性保留到reap；监督者sig0可查，其单独非零信号EPERM。
- 其他有效非零信号明确EOPNOTSUPP且不改变目标；invalid signum EINVAL，空目标ESRCH。没有假装投递handler/SIGTERM/stop/continue。已有SIGPIPE同步生成与pending规则不变，仍非完整异步信号。

## 错误、所有权与入口

组/会话更新、检查、selector以及kill目标集合固定大小无堆分配；没有新增unsafe或用户指针借用。syscall的ProcessRequest经RV trap保存完整GPR/FP/PC后退回Family，沿既有inactive root/TLB/无user borrow约定服务；不在trap里持有TaskTable指针或回收活动VM。最大UserEvent608B断言与FP汇编布局保持。

user_elf初始proc namespace准备失败原来会遗留已分配root身份，本阶段增加该分支的显式PID回滚；监督者仍由表持有且复用，不视为用户PID泄漏。Family创建失败/超时/退出Drop路径继续只回收自己用户身份。没有把内核监督者算进user children/reaped计数或减少63子容量。

## PID上界的proc接口

实际LTP在setpgid之后进入setup，发现需要/proc/sys/kernel/pid_max。本阶段同源扩展ProcKind为sys/kernel目录及只读pid_max文件，带稳定不同inode、真实目录类型、父项和有界遍历/元数据。pid_max是Linux语义的exclusive wrap boundary；当前分配器MAX_PROCESS_ID为inclusive，文本直接格式化MAX_PROCESS_ID+1并换行，不抄Linux默认值或特定测例阈值。只读策略不开放修改allocator参数；stat/read/offset/EOF、目录..、getdents和写拒绝统一走proc层。meminfo仍是原FramePool快照，新增内容不把它变成实时全机统计。

## 验证和双架构

必须验证实际父子组继承、建组/加入/跨session拒绝、首领reap后group/SID保留与PID复用、父退出收养、64用户容量、按组wait快照、sig0/真实group SIGKILL、自杀不恢复Context及被杀阻塞pipe reader最后endpoint释放。再复跑同六原始LTP，原始basic与bootstrap小门区分源适配夹具/原发布盘；未执行事项不记通过。

TaskTable/current算法双架构编译，进程事件/信号/调度运行链仍仅RV。LA无用户/PCI，known NX XFAIL不变；无完整信号、线程、exec、tty或平台评分结论。
