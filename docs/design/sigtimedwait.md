# 同步信号等待与子进程退出通知

Phase 2d 的原盘 `libctest` 在两架构均启动了 217 个用例，全部遇到 `sigtimedwait` 返回 `ENOSYS`。runner 因等待失败提前处理子进程，串口中的结果无法据此判定 libc 兼容性。

`syscall.rs` 将共用 asm-generic 的 `rt_sigtimedwait(137)` 解码为既有 `UserEvent::Signal`。RV64 和 LA64 复用原 trap 入口、8 字节信号集合、16 字节相对 timespec 与 128 字节 LP64 siginfo。两个架构使用各自时钟频率形成单调截止点。参数只在进入等待时复制，返回时不修改 timespec。信号集合排除 SIGKILL 和 SIGSTOP。

`process.rs` 在用户页表撤下后保存线程的等待集合、siginfo 用户地址和可选截止点。调度器先尝试消费匹配的线程未决信号，再检查进程共享未决信号，然后检查截止点和普通信号递送。匹配时返回信号号，零超时或截止点无匹配时返回 `EAGAIN`。现有可递送的其他捕获信号中断等待并返回 `EINTR`，默认致命信号沿用原有终止路径。有限等待并入竞赛运行的最早定时器截止点。调度器持有所有 continuation，等待中不保留对用户内存的引用。

`Family::finish_process` 发布子进程 zombie 时按值快照 PID、wait 状态与 USER_HZ CPU 时间。父进程正在同步等待 SIGCHLD，或父进程线程全部阻塞 SIGCHLD 时，标准信号在进程级队列合并，并保留首个通知的载荷。退出发布直接尝试完成正在停驻的 SIGCHLD 等待，避免父线程已被本轮信号扫描略过时，只剩一个可运行线程而不能受多就绪线程时间片抢占。消费通知不会回收 PID，`wait4` 依旧负责回收 zombie 和移交资源统计。siginfo 写回使用当前等待者地址空间。Linux 在复制失败前已消费信号，因此输出地址无效时返回 `EFAULT`，该通知不重新入队。fork 只继承动作和调用线程掩码。显式忽略 SIGCHLD 会丢弃退出通知。

当前范围是共享和线程定向队列已经能产生的标准信号，以及同步等待的子进程退出通知。异步 SIGCHLD handler、`SA_NOCLDWAIT`／显式 `SIG_IGN` 自动回收、用户发送 SIGCHLD、实时信号排队和通用停止／继续通知仍待实现。默认处置下混合阻塞掩码的多线程组只向已经等待 SIGCHLD 的线程提供此通知。两架构 ABI 和回收用例见 [阶段记录](../stages/2026-11-26-sigtimedwait.md)。

Linux v6.12 的选择顺序、超时和复制语义见 [kernel/signal.c](https://github.com/torvalds/linux/blob/v6.12/kernel/signal.c)，字段定义见 [asm-generic siginfo.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/siginfo.h)。
