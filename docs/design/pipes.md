# 匿名 pipe 与阻塞文件事件

2026-11-22。pipe2(59)接入已有四参数 FileRequest/kernel-root 事件；不是在trap里分配，也不是把阻塞读写简单返回EAGAIN。默认比赛配置可用；同一机制用于自有用户探针和原始basic，不识别程序名。

## 数据与所有权

`kernel/src/pipe.rs` 提供4096B环形字节缓冲，PIPE_BUF=4096。一个fallible Rc拥有环、端点存活计数与匿名inode；Endpoint不Clone。read/write两个Endpoint分别属于共享打开描述，dup/fork只增加原description引用，**最后一个相关FD关闭**才Drop对应Endpoint。不能按每个dup修改端点计数，否则容易提前EOF或永远不EOF。方向由端点类型和FD访问模式共同约束，fstat呈现真实同inode的FIFO，lseek拒绝。

pair先检查两份Table/pool空位，分配共享缓冲，再以最低两个FD同时发布；错误清理全部临时端点。写回用户int[2]前校验可写区，写回失败关闭两端，不漏半个FD。CLOEXEC逐FD保存、NONBLOCK存在共享description，其他pipe2标志拒绝；exec尚未接入，不能据保存标志声称已验证exec中的关闭。

读取先peek到有界内核缓冲，成功复制到当前进程的用户内存后才discard，EFAULT不消费字节；空且仍有writer才等待，无writer且缓冲耗尽才EOF。零长度忽略数据地址。写入先复制用户数据，最多4096B一次；用户数据有效且小于等于PIPE_BUF的请求（包括合计较小的writev）全写或等待，不因空间少提交前缀；更大请求可以短写。writev先验证表和总长度，用户数据后续向量错误可返回已成功复制并提交的前缀，首个错误不写入。PIPE_BUF原子性是无调度/单hart事件边界中的一致性，不宣称SMP多writer锁已实现。

读写方向错误EBADF，NONBLOCK的空/满返回EAGAIN。正长度写且无reader时采用当前默认SIGPIPE终止行为，新增 `UserEnd::Signaled(13)`，wait状态为信号13而非正常退出码。尚无通用sigaction/信号屏蔽/忽略与handler状态，不能声称完整信号系统或SIG_IGN下的EPIPE行为已支持。

所有新缓冲/端点操作为safe Rust；Rc/Cell/RefCell仍要求sole hart、SIE=0、无重入。inode来自dev0下独立单调序号（console为1，pipe从2开始），耗尽报错。环分配可返回ENOMEM，大小和FD/pool总量有界，无无界全局pipe表。

## 真正的阻塞与恢复

`Files::dispatch` 返回Return/Wait/Signal的类型化结果。Family保存FileWaiting(request)及已前进到ecall下一条指令的整数Context，**不持有用户引用、Space借用、FD RefMut或内核栈**。每轮在kernel root重试阻塞请求，数据/空间/peer关闭后才完成同一调用并写a0。重试不会二次推进sepc，也不重放已提交字节；当前阻塞只出现在未提交数据时。fork为私有mm，阻塞者的iovec不会被另一个任务修改，未来CLONE_VM/CLONE_FILES必须重新设计这一前提。

每个任务都可能在等待，不能沿用“没有Ready就panic”的旧断言。此时内核保持S态不可中断，在循环头轮询已有**整个进程族绝对期限**；到期同步Drop所有context/Space/FD，页和堆验收仍执行。不是抢占S态，也不是WFI/中断驱动睡眠队列；等待会占用CPU。旧无budget开发入口可无限等待，由宿主timeout兜底，不伪造EOF完成。

正常完成的File/Memory/Thread事件是所有权切换边界，并不要求每次都切到另一个任务。采用最多16次这类连续完成事件后轮转的通用配额；阻塞、yield、fork、wait、退出立即转交。原先每次File事件轮转，使多次write组成的printf在父子间过度交错；原始pipe虽传输/退出正确，第一次原checker仍拒绝，失败记录保留。改为有界配额后原checker接受；没有缓冲/改写stdout文本、识别测试名或修改checker，也不保证任意多syscall打印永远不交错。

这个配额不能提供任意用户CPU循环的任务级时间片：不产生deferred事件的循环仍仅由原整个族的U态watchdog约束。选择16是当前有限协作调度的工程策略，无性能最优声明。用户探针另用64次已完成fstat和等待ack的子进程，确认配额不会让已Ready的peer一直饿死。

## 验证与限制

宿主测试覆盖环绕/顺序/EOF、原子满缓冲拒绝、非消费peek、方向、同inode、dup/fork最后关闭与两FD原子分配。真实RV探针检查非法用户地址保留字节、writev前缀和原子性、非阻塞/短写、共享FD、阻塞原子writer/reader唤醒、EOF、默认SIGPIPE及wait状态、单空槽pair失败与复用、配额公平性；另一个程序故意使全族阻塞，要求真实TimedOut及完全回收。与进程/恢复/线程/FD回归和固定原盘原checker联合验收，具体快照见阶段记录。

共同缓冲库和默认内核RV/LA均构建/Clippy；LA仍没有用户/PCI执行链，不记LA官方通过。无poll/select/epoll、splice、FIONREAD/容量fcntl、packet pipe、任意信号等待/中断语义。LTP小批暴露的装载/启动与harness缺口另记，不能从basic pipe通过推断完整LTP兼容。
