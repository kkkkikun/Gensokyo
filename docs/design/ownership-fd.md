# Root凭据、真实文件所有权与基础fcntl

2026-11-23，Codex接手Antigravity的FP/ABI阶段之后。先独立检查状态布局、FP入口/返回/清理、fork、proc/信号实现与实际日志，确认原`exit01`的TPASS/退出和默认产物哈希；同时定位并修复被屏蔽SIGPIPE的丢失，再接入LTP启动依赖的所有权/FD机制。未回滚其他工具成果，未新增外部内核代码。

## 接手审查发现的边界

原SignalState只有mask/actions；管道无reader时，若SIGPIPE被屏蔽就返回EPIPE，随后解除屏蔽没有pending信号可投递。这不是“没有异步信号系统”的充分理由：该同步信号已经由内核产生，必须保留到能执行支持的处置。

新增pending位图，只生成当前实际支持的SIGPIPE；被屏蔽时合并排队，SIG_IGN不排队且设置忽略会清除已有pending。fork复制mask/actions而不继承pending。解除屏蔽或改回默认后，在kernel root、无用户/FD借用时，于下一U入口前执行默认终止；已阻塞FileWait重试产生的默认信号在该service内立即终止，不能先把EPIPE返回U再等下一边界。退出清空全部状态。

已注册的用户handler仍没有信号帧/rt_sigreturn交付。对于当前真实产生的未屏蔽caught SIGPIPE，写操作明确返回EOPNOTSUPP并保留pending，不再把它静默当作默认处置杀掉；这仍是有限ABI，不能声称完整caught/异步信号系统。后续有真实信号交付时应替换这个明确拒绝路径。sigaction的新表分配先留作候选，成功写出oldact后才发布，避免EFAULT后留下新表。

真实ABI探针新增两个子进程：masked write→unmask必须在返回用户前被SIGPIPE终止；masked write→SIG_IGN→恢复默认→unmask则应存活。宿主反例还检查pending不传给fork子进程、错误oldset指针不提前解除屏蔽、pending只消费一次。该修正先完成abi-check，再推进下面的新接口。

另纠正旧proc文档：合成文本和节点本身是内联存储，但路径resolve_target实际分配fallible临时Vec；不是“每次lookup零分配”。meminfo反映本程序族包裹层初始化时的FramePool快照，不是每次read实时更新的宿主内存统计。

## 身份与所有权

当前所有bootstrap进程及fork子进程都只有不可变root凭据（ROOT_UID/ROOT_GID=0），没有setuid/setgid或user namespace。getuid/geteuid/getgid/getegid（174–177）返回该模型的真实身份，并要求有已发布的运行进程；不是为了测试名返回一个伪造期望值。文件属主与调用方凭据分开：chown可以改变文件元数据，不会改变当前进程身份。

RamFs节点新增uid/gid Cell、可变权限mode。创建初始uid/gid为0，所有旧FD/dup/fork句柄继续引用同一个inode；chown无分配，不替换名称/数据，unlink后的FD仍能改变原inode。u32::MAX（ABI的-1）保留相应字段，ctime使用后端已有显式时钟（开发挂载仍为epoch快照，未额外声称真实RTC更新）。普通文件去除S_ISUID及可执行S_ISGID；无group执行位的S_ISGID保留其Linux历史元数据含义，未实现mandatory lock。目录不套用普通文件去特权位规则。

FileSystem增加默认ReadOnly的chown接口；MemoryVolume、RamMount、RootOverlay和ReadOnlyProc按实际所属节点路由。只读ext4和proc即使请求uid/gid均为-1也返回EROFS，不能伪造成功。不存在完整DAC/ACL、setgid目录创建继承、capability/xattr或非root进程模型，不能据这个接口宣称这些行为已实现。

fchownat(54)支持正常绝对/相对路径、AT_SYMLINK_NOFOLLOW及AT_EMPTY_PATH；当前不跟随符号链接。空路径有flag时解析实际FD或cwd的Node，不把已删除FD重定向到同名新文件；无flag、坏指针/FD、未知flag如实失败。fchown(55)共享同一后端，console/pipe所有权暂不支持（EOPNOTSUPP），不返回空成功。

随后真实LTP越过chown，紧接着停在chmod。相同后端接入fchmod(52)/fchmodat(53)，真实更新permission/special位并保留kind/owner/内容/句柄身份；只读lower/proc不改。RV64旧fchmodat只有三个参数，不能误读第四个寄存器当flags；未实现fchmodat2(452)与其扩展flag。没有按测试路径或0777值特判。

**fchownat使用第5个ABI参数**。FileRequest从4参数扩为完整6参数，trap只复制整数，用户指针仍在kernel-root服务时校验；阻塞请求同样保存完整值。最大UserEvent仍由现有大小断言约束，没改变FP/整数寄存器布局或汇编偏移。单独的ThreadRequest/SignalRequest仍保持各自参数范围。

## fcntl边界

- F_DUPFD/F_DUPFD_CLOEXEC：选择不小于minimum的最低空FD，继承同一打开描述但设置独立的CLOEXEC；非法minimum、无效fd与容量失败不替换现有fd。
- F_GETFD/F_SETFD：操作每个descriptor的CLOEXEC，不修改dup/fork其他表项；exec本身尚未实现，不能把登记测试称为exec关闭验证。
- F_GETFL/F_SETFL：读取共享status；仅实际改变APPEND/NONBLOCK，保留access mode。支持的flag变化在dup/fork间可见，APPEND真的从当前长度写，pipe的NONBLOCK真的改变等待行为。ASYNC/DIRECT/NOATIME等未实现的可变语义明确EOPNOTSUPP；锁、owner、容量等其他cmd也拒绝，不假成功。

所有新操作依赖现有sole hart、SIE=0、私有mm、失活用户根与FD池独占借用边界；无新增unsafe、磁盘写入或共享用户页。LA只承担公共库/默认构建，不增加LA用户ABI主张。

捕获handler或SIGCHLD的SA_NOCLDWAIT/显式SIG_IGN自动回收等完整语义仍未实现。对于已pending的caught SIGPIPE，解除屏蔽需要真实handler帧：当前明确EOPNOTSUPP且保持旧mask/pending，不返回成功假装已经交付。注册/查询子集不应被解读为完整信号支持。

## 验证

`ownership-probe.sh`运行自有raw ABI程序，核对真实stat uid/gid/mode、第五参数、-1保留、setid位、原盘/proc只读、错误不改元数据、unlink旧inode/同名新inode、dup最低位置/独立CLOEXEC、fork共享status/独立FDflags、实际append与pipe EAGAIN。源码镜像SHA前后相同，程序exit0/unknown0，页与任务逐项平衡，FS保留数据在完整namespace Drop后回收。

ownership-check跑默认宿主/双架构Clippy、contest双Clippy、该probe及ABI/pipe/FD回归、默认双构建；LTP只重跑同6个原始ELF观察下一共同阻塞，不每次跑全套。完整快照、失败与后续LTP日志见阶段记录，不能由自有probe或unknown0推导平台得分。
