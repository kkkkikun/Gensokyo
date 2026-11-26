# times 与单线程 CPU 记账（2026-11-24）

2026-11-26，`getrusage` 复用活动 CPU 区间快照，编码为微秒 timeval。SELF 和 THREAD 读取单线程任务，CHILDREN 查询已转移账本。Family 的 nanosleep 已挂起任务，等待时间不计入该任务 U/S。旧轮询描述按原运行解释。[阶段](../stages/2026-11-26-getrusage.md)

目标：支持真实raw153/tms，而不是因原basic仅验证非负就返回常数。Task持有原始timebase tick的Usage {own(user,system), children(user,system)}；只在ABI读取时换算USER_HZ=100，AT_CLKTCK共用同一常数。累加后再截断，避免短切片逐次取整丢时间。u128中间换算并检查signed64溢出，raw RV64 tms为4×i64/32B，NULL只取返回时钟，坏地址EFAULT且先验证完整输出范围。

## 采样与边界

库task/accounting.rs是可宿主验证的纯计数/转换状态机；RV二进制cpu.rs用原子数值承载当前单hart session，不提供引用、不新增unsafe。单hart/SIE关闭与嵌套S trap不访问该状态是互斥依据，原子不是SMP一致快照保证。

Family在选中任务后begin Kernel；架构user入口/恢复Rust包装在进入汇编前切User，Rust用户trap handler入口切Kernel，同步返回U前再切User。返回kernel root后保持Kernel覆盖该事件的文件/VM/fork/exec等服务，完成后finish归属同一个Task；终止/超时路径也收齐。调度空转、其他任务执行、无法完成的等待poll不计入阻塞任务。文件/随机重试只有实际完成的那次服务、完成wait的服务时间单独计S，失败扫描视作调度开销。

这是真实选中进程运行区间上的时钟采样，不是从创建/入等待时间到当前的墙钟差；但不是硬件逐指令或Linux精确vtime。Rust钩子与实际sret/陷入之间汇编保存/恢复、入口包装有少量U/S归属误差；SBI/M固件、QEMU主机调度也不单独扣除。当前nanosleep在S态轮询，真实占用CPU，因此计入S而非当成不消耗CPU的睡眠；将来改真正睡眠队列后必须在脱离运行时暂停采样。切片外监督者/初始装载与纯调度开销不归用户进程。

## 所有权与生命周期

fork子Usage从零开始，父继续累计；exec留在同Task保留own/children；zombie在mm/FD清理后仍保留Usage直到reap。只有显式wait消费zombie时将child.own+child.children转给父children，继承等待过的孙进程；未等的孤儿由supervisor回收不会反向计回原父。

沿既有wait4的Linux消耗次序，status copyout EFAULT仍已消费并转移一次，重试ECHILD不重复。WNOHANG0/阻塞未完成不转移。当前不实现SIGCHLD忽略自动回收语义、CLONE_VM线程组或getrusage/process CPU clocks，不能从times推出这些兼容性。

times返回自本kernel Clock.start原点以来USER_HZ滴答，这是Linux允许的任意过去原点，并非Unixepoch时间。self tms读取时叠加当前session快照不改变累计基线，finish仍只计一次；读取本身不清零。原始u64累加饱和是极长运行的界限，非无限精度。

## 选型与验证

选择Rust入口采样，保持现有汇编、trap frame与528B用户Context布局；代价是上面的边界误差。直接取所有墙钟时间会把阻塞计CPU，单纯按syscall次数/返回常数不能反映运行；目前都不采用。将来SMP/抢占/更精确需求出现时需每hart状态与更接近硬件切换的采样，当前设计不宣称覆盖它们。

自有times.c验证用户忙算增长、S态实际轮询增长、阻塞父与工作子隔离、fork零/未wait zombie无累计/wait EFAULT一次转移、等待过的孙进程、exec后全四字段保留、NULL/EFAULT与跨页输出不部分写；最终原basic匹配checker另列。LoongArch仅公共纯逻辑/构建回归，尚无用户执行实现。完整命令/源码与日志见[阶段记录](../stages/2026-11-24-times.md)。
