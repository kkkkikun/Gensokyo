# 捕获 SIGINT 和用户信号帧

2026-11-26，现有双架构用户帧已复用于定向实时信号 33，发送元数据与同步等待共用。后续设计见 [线程定向信号](thread-cancellation.md)。

此前两套原 LA `clock_nanosleep01` 已通过 SIGTERM 清理，但捕获的 SIGINT 没有执行处理器，余量断言失败，第二个变体触及 15 s 预算。本轮在现有 Family 边界加入 SIGINT 的用户态交付、139 号 `rt_sigreturn`，以及 115 号休眠的中断返回。

## 两种 LP64 帧

以 Linux v6.12 的 arch signal.c、ucontext/sigcontext UAPI 对照。两架构帧都在正常用户栈向下 16 字节对齐，开头 128 字节 siginfo，接着是 ucontext。帧内 mask 偏移 168，mcontext 偏移 304。SI_USER 的进程 ID 来自实际发送者，单凭据内核的 UID 为 0。

| 架构 | 机器上下文 | 帧长 |
|---|---|---:|
| RV64 | PC 与 x1–x31，D 区 32 个 FP 寄存器和 fcsr，保留字与 END 为 0 | 1088 字节 |
| LA64 | PC/r0–r31，SC_USED_FP，带 magic 和 size 的单条标量 FP/FCC/FCSR 记录，随后为 END | 880 字节 |

处理器三参数是信号编号、siginfo 指针、ucontext 指针。每个地址空间首次交付时从已有空闲区选择器按需分配一页私有 RX 代码，指令仅调用 139 号，用户栈保持 NX。用内核身份映射填入 8 字节后同步指令取指。mmap 固定覆盖、munmap 和 mprotect 拒绝碰此页；fork 随地址空间复制，成功 exec 清除，退出释放。没有新增启动页预算或页表全局状态。

内核只记录本任务至多四个当前帧基址。递归信号按 LIFO 返回，超过容量或帧构造失败按 SIGSEGV 终止任务。fork 继承当前帧的地址和内容，未交付信号不继承；exec 清除活动帧。返回要求当前 SP 等于栈顶活动帧，完整拷入用户线格式再检查 PC 的用户可执行权限、对齐、SP 所在用户范围和扩展头。校验通过后才提交 GPR/PC/标量 FP 和 mask。用户帧不包含特权 CSR，恢复路径继续使用固定的 U/PLV3、IRQ 和扩展策略。LA 拒绝带开启且待处理 FP 异常的恢复帧。

## 调度和休眠

kill 的 SIGINT 标准信号合并并保留首个发送者。屏蔽时留待交付，动作转为忽略后清除；捕获以当前动作构造帧，合并 sa_mask，并按 SA_NODEFER/SA_RESETHAND 更新 mask 和动作。默认致命信号优先于捕获交付。失活页表上执行交付、拷贝和回收，不在 trap 中保留用户对象引用。

未来的 `clock_nanosleep` 在槽内保存截止、原请求和可选用户余量地址。SIGINT 在截止前交付时，从同一计数器计算余量，向上取整并钳制到原请求。有效相对 rem 回写后返回 EINTR，非法相对 rem 返回 EFAULT，绝对模式永不访问 rem。处理器经 139 返回到 syscall 之后，SA_RESTART 不会重启这个休眠。已完成的睡眠继续返回 0。musl 将 REALTIME 相对休眠以及 usleep 分流到 101，故 Family 内的 `nanosleep` 使用同一个可调度、可中断的等待类型，仅无 Family 的架构探针沿用同步等待。其他已挂起的 Family 等待可中断为 EINTR，未实现其通用 SA_RESTART 机制。

本轮只交付捕获 SIGINT，其他捕获动作保持以前的边界。没有 altstack、RV V、LA LSX/LASX/LBT、完整 vDSO 或 Linux 任意合成 sigreturn 帧。调度仍为单 hart 协作式，运行中的用户自旋不会被新信号主动抢占。
