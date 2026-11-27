# wait4 的资源统计回写

2026-11-26，`wait4` 接受 `WUNTRACED`、`WCONTINUED` 与 `WNOHANG` 的组合，双架构共用参数解码。当前进程模型只产生退出事件。该接口保持匹配 PID/进程组、真实终止状态、回收和 rusage 规则。LoongArch 原盘 shell 的反复 EINVAL 由此解除。[原盘阶段](../stages/2026-11-26-busybox-lua.md)

2026-11-26 增量。已接入 `getrusage`。它复用编码，按自身、当前线程和已回收子树选择账本，读取不会消费资源。下文关于 getrusage 未实现的描述属于原阶段。[新增设计与验证](../stages/2026-11-26-getrusage.md)

RV64/LA64 原始 wait4(260) 支持非空 rusage。请求仍由 trap 保存原始用户地址，在父子都已切回内核根后由 Family 处理。匹配 PID/组和已退出子进程的既有规则保持。缺少匹配子进程的 ECHILD、存活子进程的 WNOHANG=0 以及未完成的阻塞等待均不写用户缓冲。

找到 zombie 后，Family 取出资源样本，回收 PID，然后把子进程和它已等待的后代用量传给父进程。回写顺序与 Linux v6.12 kernel_wait4/sys_wait4 一致，先状态、后 rusage。若 status 无效，rusage 不写。若 rusage 无效，已经写入的状态保留。两种 EFAULT 均不会重新产生 zombie，账本只转移一次。用户区间由现有 copy_to_user 全范围验证，不重新建映射或新增 unsafe。

LP64 rusage 为 144 字节。ru_utime/ru_stime 从原始计数器 ticks 转为规范化的 timeval，以微秒字段保留亚 USER_HZ 精度。包含被回收任务及其已经等待的子树，未等待且被收养的子进程不计入。ru_maxrss 是各自及已等待后代的用户驻留页峰值的最大值，以 KiB 编码，不把同时驻留的进程相加。其余未计量的计数器返回零值。本轮不增加 getrusage、WUNTRACED、WCONTINUED 或 waitid。

驻留峰值在已提交的用户映射边界采样。包括实际持有帧的私有页、共享别名、栈和 brk，排除整页 EOF 的无 backing 保留；PROT_NONE 若仍持有帧则计入。内核叶、页表和分配器元数据不计入。采样不分配。fork 子 mm 从自己的实际现有映射开始，父进程历史峰值不直接继承。exec 成功替换及退出前保存旧 mm 峰值，之后再释放。所有权、回滚和双架构用户空间隔离保持原规则。当前文件未实现每个 Linux 计量字段，所以结果仅覆盖已测量的 CPU 与用户驻留页。
