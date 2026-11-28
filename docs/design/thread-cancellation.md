# 线程定向信号 32/33 与 POSIX 共享文件

2026-11-28，Phase 3s 按与信号 33 相同的每线程 8 槽有界 FIFO、`SI_TKILL` 信号帧和停驻 `EINTR` 机制接入 `SIGRT_32`（32 号信号，glibc 内部取消信号 `SIGCANCEL`），详见 [Phase 3s 阶段记录](../stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)。

2026-11-27，动态链接器发布 TLS 时可使用 [单核 membarrier](membarrier.md)，避免进入原盘 libc 的信号 34 回退。

原盘 musl 的 `pthread_cancel` 先写目标线程的取消标记，再用 `tkill` 投递信号 33。取消处理、取消点和线程退出由用户态 libc 的标准路径负责。

RV64 和 LA64 共用 `task/signal.rs`、`process.rs` 的定向投递，以及各自原有的标量浮点和整数信号帧布局。信号 33 的待决实例进入目标线程的有界 FIFO，每线程最多八项，满时返回 `EAGAIN`。屏蔽信号保留队列。忽略设置清理对应待决项，`sigwait` 或处理函数每次消费一个实例。进程级处置和线程级屏蔽保持分离。进程定向普通信号继续合并。

信号帧复用同步等待的 LP64 `siginfo_t` 编码。线程定向调用携带 `SI_TKILL` 和发送者 TGID，进程发送和原同步断管继续按所属来源编码。目标已经停驻时沿用现有的中断机制，把 `EINTR` 放入已保存的续体，处理函数可读取原 PC、修改用户上下文，再经 `rt_sigreturn` 继续。信号帧完成写入后才提交处理函数和屏蔽字。当前普通阻塞续体遵循现有 `EINTR` 规则，通用 `SA_RESTART` 和备用信号栈仍待实现。其他实时信号与进程定向 33 未扩展。

`shm_open` 在打开文件期间由 musl 禁止取消，并使用 `/dev/shm` 下的普通文件。启用可写根目录的磁盘入口通过已有 boot-owned RAMFS 补上缺失的 `/dev` 与 `/dev/shm`（`01777`）。目录、配额、FD、共享映射租约、unlink 后的存活及最终回收沿用原路径。保留下层已有节点，并让 `ReadOnlyProc` 继续补充设备条目。`/dev/shm` 与可写根目录同生命周期。[阶段记录](../stages/2026-11-26-thread-cancellation.md)
