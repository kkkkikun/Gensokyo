# 单核 `membarrier` 与动态 TLS 发布

原盘 musl 动态链接器在传播新 DTV 指针前请求 `MEMBARRIER_CMD_PRIVATE_EXPEDITED`。调用失败时，libc 用线程定向信号 34 发起用户态同步，再借信号量等待应答。原盘跟踪观察到这条回退的十次投递均失败，随后主线程与十个工作线程均停在 futex。

`membarrier.rs` 支持 Linux asm-generic syscall 283 的 `QUERY`、`REGISTER_PRIVATE_EXPEDITED` 和 `PRIVATE_EXPEDITED`。查询返回实际命令掩码 24。未注册的 private expedited 返回 `EPERM`，非零 flags 和其余命令返回 `EINVAL`。这三个命令不使用 cpu_id。注册和执行私有屏障时均发出完整硬件内存屏障。

调用经现有 `ThreadRequest` 到达 Family，在用户页表撤下后运行。RV64 和 LA64 目前只有一个 hart 执行用户态。兄弟线程既不能与调用者并行执行，也不会从另一个 hart 带来未完成的用户访问。完整的 `SeqCst` fence 约束这一个 hart 上此前用户片段与后续片段之间的内存访问顺序。

注册标志由 `Process` 持有，与地址空间同行。同一个进程的 `CLONE_THREAD` 线程共享它。私有 `fork` 初始复制注册状态，随后各自持有。成功提交新 `exec` 映像后重置，准备失败保留旧状态。这个实现的并发依据为当前单活跃 hart；扩展到 SMP 需要按实际运行掩码同步远端 hart。sync-core、RSEQ 和全局屏障保留为未支持命令。[阶段记录](../stages/2026-11-27-membarrier.md)
