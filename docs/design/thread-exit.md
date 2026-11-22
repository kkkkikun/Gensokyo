# 线程登记与独占地址空间退出清理

问题：真实比赛盘的 libc 启动调用 set_tid_address(96) 和 set_robust_list(99)。此前返回 ENOSYS，即使原 checker 接受输出，也不能把这些程序记作所需调用均受支持。实现保存真实任务状态，退出时完成有界用户内存清理，不按测试名特判。

当前一个进程只有一个线程，gettid(178) 返回实际 PID。ThreadState 属于进程槽，不属于全局调度身份，也不随普通 fork 复制；子任务从空登记开始。set_tid_address 保存地址并返回真实 TID，不立即读写地址。set_robust_list 只接受 RV64 的 24 字节 head 长度，保存地址、不提前解引用。get_robust_list(100) 支持自己和同一进程族的真实 TID；任务均为相同固定凭据，尚无凭据切换或跨族查询。不存在的 TID 返回 ESRCH。按 Linux 顺序先写长度，再写 head，后者 EFAULT 时保留已经成功的长度写入。

登记请求在 trap 中只解码为 Thread 事件。释放活动 Space 借用、恢复 kernel root/TLB 并清理活动指针后，调度器才访问任务槽。恢复点 sepc 只前移一次。正常退出、用户故障及整个进程族预算回收都在丢弃 Space 之前撤销登记。Zombie 不保留用户空间或旧 head。

robust walker 通过页表检查的用户拷贝读取 head、相对有符号偏移和 pending 节点；先取 next，再更新本节点，pending 去重，最多遍历 2048 个节点。只改实际属于退出 TID 的字：保留 WAITERS，设置 OWNER_DIED，清除 owner；错误所有者不修改。pending 的未持有非 PI 节点只产生唤醒请求记录。坏地址、溢出、非对齐或不可写页静默停止，不能导致内核 fault、泄漏或无限循环。所有状态先撤销，重复清理为空操作。

这里没有并发用户内存：单 hart、SIE=0、独占私有 Space、共享映射和 CLONE_VM 被拒绝，因此检查与修改不需要与另一个用户线程 CAS 竞争。此依据失效前必须先实现同步、futex 等待队列和唤醒。PI 位被解析且可标记 owner-death，但没有 PI 等待队列/优先级继承支持。统计 wake_requests 不表示实际唤醒过任何线程。

特别核对 Linux mm_release：只有 mm_users>1 才向 clear_child_tid 存零并唤醒；当前独占 mm 路径仅撤销登记，不能无条件清零。辅助测试可模拟共享 mm 的存零请求，但生产调用固定为独占，不能据此宣称共享线程已实现。

选择单独的无堆分配 ThreadState/用户内存接口，让登记生命周期和调度、FD、VM 所有权分开；避免把裸用户指针变成 Rust 引用。相比让 trap 修改全局状态，这保留了任务隔离和明确的退出次序；相比完整线程/futex，现在的独占模型足以覆盖启动登记，后续 LTP 共享/同步用例仍需另行实现。算法可在宿主及两架构编译，实际 syscall/进程执行目前仅 RV，LA 用户态未实现。

实现入口：kernel/src/task/thread.rs、process.rs、syscall.rs、user.rs 和 arch/riscv64/trap.rs。验证入口：thread-core、thread-probe、thread-check；真实原盘和固定 tag checker 另验，探针不计官方通过数。234宿主/双默认与contest Clippy、物理页探针、真实用户登记/查询/父子握手、process/resume/VM回归均通过；源夹具保持19/32。run.33d22ddc原盘两组各19项现满足匹配checker、exit0、unknown0及资源平衡。归档与失败细节见../stages/2026-11-22-thread-exit.md。

行为核对 Linux v6.12 kernel/fork.c、kernel/futex/core.c 和 kernel/futex/syscalls.c；独立 Rust 实现，不直接复制第三方源码。来源摘要见 references.md。本阶段由 Codex 实现、审查和验证，未执行 git 暂存、提交或平台提交。
