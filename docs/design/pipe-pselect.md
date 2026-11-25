# 原生 pselect6 与就绪集合

RV64/LA64 的 LP64 `select()` 通过原生 72 号 `pselect6` 进入内核。先解码第六个参数中的可选 `{sigset 指针, size_t}`，再解码相对 time64 超时和三个可空集合指针。原生 syscall 可以回写剩余时间。临时掩码沿用原 [ppoll](pipe-ppoll.md) 等待，正常返回恢复旧掩码，捕获的 SIGINT 由 sigreturn 恢复。

负 nfds 返回 EINVAL，正值限于进程实际固定文件表大小 128。读写按 Linux LP64 整个 64 位 ABI 字拷贝，忽略 nfds 以上的输入位；该范围的返回位会清零，后续字不受影响。三个输入集合在挂起前捕获到两个字的拥有快照，输出单独计算。等待期间没有用户引用或打开描述引用；其他任务即使共享输入页也不能改变待扫描的集合。

同一 descriptor readiness 扫描供 ppoll 和 pselect6 使用，避免两份管道存活规则。仍有数据的管道是可读，最后写端关闭后的 HUP 同样进入读集合，允许调用者读取 EOF。ERR 可唤醒读/写集合，异常集合只接受 PRI。普通文件就绪沿用原 ppoll。某个选中的 FD 不存在时整个请求返回 EBADF。成功的返回值是三个结果集合里的位数之和，一个 FD 可分别计入读和写。超时返回 0 并清空三个输出；EINTR 不回写集合。成功与超时提交前均验证所有输出范围，避免坏地址造成半写结果。

共享 Family 等待持有快照、可选 deadline 和旧掩码。真实 readiness 先于超时和中断结果；信号处理器仍在恢复用户执行前运行。两个架构的文件语义一致，无新 trap、VM、定时器或堆分配规则。仅支持现有 readiness 后端，原生老 select、新 select 与 32 位 time64 兼容 syscall 不在本阶段。

在后续原 `pselect01`/`02`/`03`（`musl`/`glibc`）及双架构补充探针中验证了 `tst_timer_test` 超时精度、闭合 FD 跨两字（含 `nfds=128`）`EBADF`、忽略 `>= nfds` 的闭合位、`nfds=0` 与只读 `fd_set` 页（`PROT_READ`）在提交前的原子 `EFAULT`，以及负/越界 `timespec` 的 `EINVAL`，无需修改内核实现即满足全部约束。
