# RV 时钟、gettimeofday 与 nanosleep

2026-11-26，双架构磁盘入口使用 [RTC 实时时钟](realtime-clock.md)，无有效 RTC 样本时保留启动时间回退。下文保留最初 RV 时钟阶段及其后续演进记录。

2026-11-25后续：[双架构 clock_nanosleep](clock-sleep.md)以真实截止在 Family 内阻塞和恢复。下文的 trap 内轮询描述 101 号 nanosleep 的历史机制。

原 LTP 采样的 [CPU 信息和时钟分辨率](clock-probe-environment.md) 与上述硬件计数器共用数据来源。

2026-11-19更新：可选suite可用SBI TIME限制用户执行，nanosleep轮询会合作检测预算并在释放借用后终止程序，见[watchdog](watchdog.md)。它不提供调度sleep或通用S态抢占；原无限预算适配器的睡眠语义不变。下文保留时钟阶段证据。

## 来源和软件时刻

`boot/fdt.rs` 从根子节点/cpus的timebase-frequency读取非零时基，检查长度、大端解码和重复值；缺失保留None，不猜CPU主频或测试延时次数。RV `arch/riscv64/time.rs` 读time CSR，架构无关`time.rs`用u128换算秒/微秒与余数，避免ticks乘百万溢出。当前实际QEMU DTB报告10,000,000 ticks/s。

启动时保存ticks原点，软件时刻取1970-01-01加该原点后经过时间。这是没有RTC驱动/外部校时的明确软件初值，不是当前UTC/北京时间/服务器时间；代码没有RTC驱动不证明硬件不存在。当前无settimeofday或timer IRQ，不支持跨时钟源校准。读数倒退报告错误，尚未声称计数器回绕恢复。

时钟状态当前只引导初始化、单核关中断；origin先写，frequency以release发布，读者acquire频率后取origin。两原子不是通用并发重初始化协议，未来调度/SMP或校时需另定同步。Timebase内部通用u64结果与Linux signed time_t的序列化范围区分：用户序列化调用now_signed检查i64范围，越界返回EOVERFLOW，不把u64极值写成负时间。

## 用户ABI与错误

gettimeofday169按已核对用户库的两个64位值写timeval，timezone为两个32位值，共16/8字节，无Rust padding。NULL指针不写，非NULL范围先验证可写，再copy_to_user；失败-EFAULT，时钟不可用不返回伪造时间。当前分别处理tv/tz，因此第二个缓冲失败时第一个可能已写，不声称两个缓冲事务原子性。

调用路径不在官方输出窗口插入诊断。未知调用仍-ENOSYS。RV有实际clock读取与用户态syscall路径，LA只保留通用描述/算法，没有该用户态路径或对应执行证据。

## 实验

run.JiE5Jdm8（check/官方五项）与run.FrCcUk1d（完整smoke）同dirty归档`0d9162fa9fe4d9691f348fa17879ca4365690ac62acc9ce6c597f8fda1a81772`，基于7b6965e，固定镜像/资源不变。83项宿主/双架构Clippy，write/getpid/uname/brk/gettimeofday原checker依次2/2、3/3、2/2、3/3、3/3；gettimeofday实际start18/end55/interval37，退出0、身份清零、帧261041→261041。标准46/2、新RV user两profile（三轮十一场景、两定向项）及nested保持。

纯换算测试覆盖零频率、原点、余数、进位、倒退、极大ticks/频率；用户探针覆盖成功/NULL/坏指针/跨页与真实时钟推进。Codex直接读取源码、元数据与日志后接受此有限阶段，未亲自重跑服务器。官方延时循环内的12500000不是当前硬件频率，不能用checker成功替代时基证据。

## nanosleep 的阶段选择与边界

syscall101用统一用户拷贝读取16字节的两个有符号64位字段；负秒、负纳秒或纳秒不少于十亿返回EINVAL，不可读范围返回EFAULT。Timespec字段私有，构造和换算均验证范围。纯换算用u128计算duration×frequency，向上取整为tick；截止tick加法也检查溢出，不能把过长请求截短。未初始化时基返回ENOSYS，超出表示范围返回EOVERFLOW。

RV Clock.deadline读取真实time计数，wait_until轮询至截止。当前只有一个用户程序、关中断且没有调度器，因此采用这个小机制避免伪造等待；代价是全程占用CPU。没有引入无其他任务可运行的等待队列，也没有把裸wfi当定时唤醒。未来多任务必须用睡眠队列与定时器阻塞/唤醒替换此路径，不能沿用它宣称已有调度睡眠。当前无信号/EINTR；成功不访问rem，也不写剩余时间。不支持通用计数器回绕恢复。

run.nCsKV6FU（check、六项官方构建/执行、默认make all）与run.OA1J1wbu（完整smoke）同dirty归档`8d758ea6b454ff10cd9f39e54fbd2d977f2666b9dce2668cf1d45a16b2f02e7d`，基于7b6965e，固定镜像/资源不变，状态均0。88项宿主、双架构Clippy；write/getpid/uname/brk/gettimeofday/sleep原checker分别2/2、3/3、2/2、3/3、3/3、2/2，真实exit0/身份清零/帧261041→261041。sleep适配C ELF为`c730dff87b06dc0c26ec1426549c86cc0263ff3c23abfed6af36092fb348f039`。标准46通过/2 LA NX XFAIL；两profile用户探针各三轮十二场景36/36、两定向项和nested保持。

官方get_time返回毫秒，而sleep(1)检查仅要求差值>=1毫秒；原checker不能证明一秒请求的严格时长。自写探针另经gettimeofday跨秒正确地核对至少1毫秒和1秒，覆盖零请求、坏指针、非法字段。测量请求重置两个字段；分支比较秒/微秒差避免乘法。此前mul在global_asm被拒绝是已观察构建失败，不能推断rv64imac缺M扩展；确切feature设置原因未调查。此探针使用同一时钟源，不构成独立外部精度校准，也没有测量最大延迟。

Codex直接读取实现、探针、元数据和日志后接受有限阶段，服务器由MiniMax运行，Codex未重跑。当前RV6/32、LA0/32，总目标继续；无文件系统、调度器或LA用户态的差异不由通用时间算法掩盖。
