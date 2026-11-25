# 零文件描述符的 ppoll

后续增加了[管道与普通文件的 ppoll](pipe-ppoll.md)。下文保留零描述符阶段的范围与实现动机。

原 LA `kill06` 和 `kill08` 的子进程执行 libc `pause()`，两套 libc 都回退为 73 号 `ppoll`，零描述符、无时限、无替换信号掩码。过去每个用例的五个子进程收到 ENOSYS 后仍能被组 SIGKILL 清理，组信号断言通过，却没有证据显示它们按要求等待。

RV64/LA64 共用现有 FileRequest 和 Family 边界。nfds 按 Linux unsigned int 解码。零描述符时忽略数组指针，无超时指针就等待信号，有超时指针则完整读取 time64 并计算相对硬件截止。非零 nfds 返回 EOPNOTSUPP。该路径不访问 FD 表、不轮询设备 readiness、不新增硬件定时器或堆对象。

有临时信号掩码时复用已校验的 SIG_SETMASK 逻辑，保存用户原 mask。空掩码指针忽略 sigsetsize。校验错误发生在任务进入等待之前；非空掩码的错误不提交。等待状态通过进程 stat 反映 S。既有默认致命信号直接终止任务，捕获的 SIGINT 以 EINTR 唤醒并进入已有信号帧，处理器先按临时 mask 运行，sigreturn 恢复原 mask。已经挂起的可交付信号可在 syscall 边界直接处理，不错过唤醒。

无可交付信号时，计数器到期才返回 0。超时恢复原 mask 后再检查使能的待处理信号，保证处理器先于超时成功返回后的用户指令。原 Linux raw ppoll 在退出时回写非零超时的余量。回写失败保留返回结果，零超时不写，和原 `nanosleep` 的 EFAULT 规则分别处理。信号捕获仍沿用现有 SIGINT 范围。整个挂起状态只持有截止、原时长、用户地址值、可选旧 mask 和保存的用户上下文，没有跨切片引用。
