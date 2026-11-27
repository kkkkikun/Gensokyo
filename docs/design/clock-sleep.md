# 进程的 `clock_nanosleep`

RV64 和 LA64 的 64 位 ABI 共用 115 号调用与两个有符号 64 位字段的 `timespec`。trap 通过既有 `ThreadRequest` 保存上下文并把 PC 推过 syscall 指令。Family 在内核根恢复后校验时钟、复制 16 字节请求，拒绝不可读地址、负秒数和超范围纳秒。相对量从当前硬件计数计算，`TIMER_ABSTIME` 按相同 `clock_gettime` 的时间域解释截止点，再换算成单调 tick。时钟 tick 向上取整、加法检查溢出；当前可表达范围之外返回 EOVERFLOW。相对零值和已到期的绝对请求立即返回。flags 按 Linux v6.12 的 hrtimer 时钟路径只读取绝对位。

支持 REALTIME、MONOTONIC、BOOTTIME。REALTIME 使用 [RTC 实时时钟](realtime-clock.md)，无样本时回退到启动纪元。BOOTTIME 与 MONOTONIC 共用没有系统挂起的持续计数。已知但当前不支持的时钟返回 EOPNOTSUPP，其他 ID 返回 EINVAL。

未来截止仅留下已保存返回值的上下文及任务自身的 `ClockSleeping(deadline)`。无跨切片用户指针、缓冲、独立堆分配或新增硬件 timer owner。就绪兄弟任务可以运行，procfs 会看到实际的 S 状态。每次调度边界扫描有界进程表，到期转为 Ready。没有可运行任务时，沿现有 IRQ 关闭的循环轮询，继续检查 family watchdog 和 LA 单次 ITIMER_REAL。当前调度仍是协作式，持续占用用户态且未进入任何调度边界的任务可延迟兄弟任务恢复。

成功时不读写 `rem`。SIGKILL 或默认致命信号结束任务时，统一 stop 路径清掉上下文并把睡眠状态替换为 Zombie。[捕获 SIGINT](caught-sigint.md)已支持中断和相对余量回写。Family 内的 101 与 115 共用可调度等待，处理器返回后使用 EINTR 或 EFAULT。只有独立架构探针的 101 沿用 trap 内等待。
