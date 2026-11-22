# 当前系统调用子集

最新新增fstat80、newfstatat79有限标志子集与getdents64 61，读取真实inode、显式stat/dirent编码并共享不透明目录cookie，证据/错误边界见[file-metadata](file-metadata.md)。源夹具19/32不等于官方预编译盘：实际原盘尚全部装载拒绝，见../platform-image-audit.md。

2026-11-20：getcwd17、dup23、dup3 24、chdir49、只读openat56、close57、普通文件lseek62/read63、真实FD write64已接拥有型File事件，语义/错误/单次短读/只读边界及实际17/32矩阵见[文件设计](files.md)。普通文件写/create和stat/getdents等仍未完成；标准console后端不等于只存在FD1/2。下文较早单任务限制保留作过程记录。

进程后续：已接 clone220（独立地址空间、flags=SIGCHLD）、wait4 260（正PID/-1、0/WNOHANG、无rusage）及真实 getppid173，有限语义、错误写回顺序与证据见 [进程族](process.md)。根/孤儿 parent0 是实际状态，不保证独立根程序的官方 getppid 断言通过。下文早期未知调用列表保留为阶段过程。

本页记录已实现和已验证的子集，不以调用数量宣称 Linux ABI 完整兼容。当前只有 RV 用户态；LA 保持内核构建/回归，没有对应实跑结果。号码来源为固定官方测试库的 riscv64 generic 表，架构陷入只解码寄存器，语义在 `kernel/src/syscall.rs`。

## write、exit、getpid

write/exit 的用户拷贝、错误和返回约定见 user-mode.md。getpid(172) 返回实际发布的 TaskTable 身份，没有运行身份时报告 -ESRCH；身份分配与退出见 task.md。getppid 尚未实现，没有真实父用户任务时不捏造正父ID。未知调用继续返回 -ENOSYS。

## uname

uname(160) 采用 `kernel/src/uname.rs` 的固定390字节结构：sysname、nodename、release、version、machine、domainname各65字节。用单个字节数组避免Rust padding，设置字段时长度留足NUL、字段余字节清零，不从内核未知内存拷贝。布局由实际官方uname.c的同名结构及库测试交叉核对。

报告自有系统身份Gensokyo/gensokyo，version为实际项目名和CARGO_PKG_VERSION，machine使用实际arch名称，domainname为空。11/20实际GLIBC2.35证明release不能把项目0.1.0当LinuxABI版本：现有RV/Linux人格声明目标为`4.15.0-gensokyo-abi+0.1.0`（4.15来自RV LP64基线），实际项目仍0.1.0。这个字段是兼容目标，不是宿主内核版本、完整4.15功能保证或平台通过证明；未支持调用仍ENOSYS，不按测试名/调用者切换结果。旧release=包版本方案及修正证据见elf-runtime.md。

调用方的390字节范围在写前完整验证为用户可写，检查溢出/跨页/内核地址；失败-EFAULT且不部分写入，再经copy_to_user复制。实现仍依赖单核、中断关闭、空间映射在调用期间稳定的既有约束，未增加SMP/信号等并发语义。

## 证据与限制

最终run.yJZ5GzQC（check/官方write/getpid/uname）与run.zbGRSf65（完整smoke）均Status0，dirty归档同为`ba780e31a1fa81a1f4ac3045dea12d213c36d1b519ab276614f08eabc6050dfe`，基于7b6965e，固定镜像/资源不变。76项宿主测试、默认双架构Clippy，官方三例原checker2/2、3/3、2/2，真实exit0、身份撤回和帧261044→261044；标准46通过/2XFAIL、新user两profile（三轮七场景及两定向项）和nested保持。

uname原checker只看Uname前缀，不能证明六字段正确；因此另用结构序列化、字段终止/清零/边界宿主测试，以及null/内核/跨页错误、有效结构写入用户探针覆盖。Codex直接审查代码和上述日志后接受此有限语义，服务器实跑由MiniMax执行；不是开发者已独立掌握或官方平台成绩。

当前RV3/32、LA0/32。brk/映射、时间、调度、父子进程、文件系统等仍待后续阶段；总目标未完成，不把三例initrd独立启动等同于execve或整组runner。
