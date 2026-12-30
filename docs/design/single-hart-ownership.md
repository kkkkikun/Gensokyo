# Phase 52 · 单核执行权与对象生存期

当前实现一次只有一个核进入内核调度。内核常规路径关中断，用户态接收时间片抢占。本文把“谁能改变对象”和“哪些证据在调度后失效”列为后续启用副核的前置条件。序号、原子标志和页表标签都不自动提供多核独占性。

## Phase 53 的副核边界

启用 smp-boot 后，引导核仍独占下表的内核服务。引导核清零 BSS 后，按逻辑编号 i 分配 `SECONDARY_STACKS` 的第 i−1 段，每段 16 KiB，每个副核只用自己的栈。启动前这些段没有活跃借用，发布后即使握手超时或停驻也不回收，直至系统复位。副核物理直访，不具备页表保护或栈保护页。

仅通过 `SLOTS` 原子字段交换硬件 ID、实测 SP 和状态。引导核发布 START、STOP，指定副核发布 PARKED、QUIESCENT。每次状态交接采用 Release 写与 Acquire 读。状态发布前写入的硬件 ID 和 SP 在对应读取后才消费。副核不执行全局初始化，不使用控制台、陷阱栈、分配器、Family、页表或用户态入口。不可将此协议用于热插拔或栈复用。详见 [Phase 53](../stages/2026-12-30-phase53-secondary.md)。

## 调度入口

```text
process::run  持有 Family、TaskTable 借用、文件池和缓存
  ├─ 唤醒与选择    fast_resume / 实时短扫描 / RealtimeIndex::select
  ├─ 准备现场      校验槽和根，发布身份，启动 CPU 计时
  ├─ 一次用户执行  FastFileGuard → 可选 DirectSwitchGuard → dispatch::enter
  │                  └─ 用户陷阱可能切换到同族另一线程
  ├─ 收回执行权    撤销 DirectSwitchGuard → 清理 FastFileGuard → 核对返回槽
  ├─ 处理事件      profile、classify → 原有系统调用、信号与阻塞处理
  └─ 结算与退出    retire → 下轮选择，或正常结束时 reap → Family::drop
```

1. [task/dispatch.rs](../../kernel/src/task/dispatch.rs) 是可在宿主测试的选择规则。优先级从高到低为实时线程、实时进程的普通同伴或处于前四次启动优待内的新线程、其他普通线程。同优先级保留从游标起遇到的首项。停止进程不被选中，原就绪计数口径不变。无竞争的文件唤醒保留旧的优先级哨兵。预算、半时间片边界、饱和加法与身份清理条件分别有用例。
2. [process/dispatch.rs](../../kernel/src/process/dispatch.rs) 是架构相关的调度边界。完整扫描只读 Family，写入本轮实时索引。短扫描 poll_workers 可把已到期的睡眠者标为就绪。实时索引将优先级变更与同伴登记集中到 note_worker、note_sibling，实时槽溢出时退回全扫描。槽号仅在当前独占期间有意义，不能发给另一核。已有快速恢复、定时器到期、等待扫描和具体事件处理仍在 [process.rs](../../kernel/src/process.rs)。首次只允许根任务在无保存现场时用入口寄存器，恢复路径才增加 resumptions。
3. DirectSwitchState 借用当前调度栈。陷阱内可能完成读写、唤醒、clone 或退出，并更换 current_idx。两个 guard 必须在原栈帧存活期间撤销。先收回交接权，再提交延后删除并清除快速路径指针。对实际返回线程重新读进程槽、TID、优先级和游标，之后才能分类事件。不能把先前选中的线程当成必然的返回者。
4. 立即恢复同一线程时允许保留计时区间。其他情况下仅清理尚未撤销的身份，结算仍打开的 CPU 区间。交接已有时间戳时以该采样为界。处理过程中退出并已结算的线程不得重复计费。
5. 正常结束时 reap 消费 Family，之后核对打开描述和任务 ID。超时或错误仍由 Rust 的 Drop 链执行清理。Family 先清理线程和 robust/futex 状态，再恢复内核根，随后释放用户空间、文件及身份。外层 ext4 页缓存与打开文件池的寿命必须覆盖 Family。后续多核必须等待所有参与者撤销借用并切离这些根。

## 手写 Sync 登记表

以下路径相对 `kernel/src`。普通使用者都受单核和非重入约束，即使已有局部锁也不能推断调用链可并行。末列是下一阶段要满足的条件。

|源码|手写 Sync 类型|对象|当前所有者与有效期|跨核前的动作|
|---|---|---|---|---|
|console.rs|LogCell|LOG|启动核的日志环，操作内独占，内核常驻|独立紧急输出和每核缓冲，禁止中断重入同一写锁|
|entropy.rs|Source|SOURCE|启动后常驻，短时尝试加锁，失败返回不可用|保留获取失败语义，核对 IRQ 调用方及状态发布|
|heap.rs|LockedHeap|ALLOCATOR|全局堆，Acquire/Release 短锁，调用方关中断|禁止持锁分配或日志重入，制定 IRQ 规则|
|block_device.rs|StaticBlockCache|BLOCK_CACHE_DATA|只读块缓存由 BLOCK_CACHE_IN_USE 独占|先由一个队列执行者操作，防止标签与块数据分离发布|
|fs/ext4_file.rs|KernelExt4Cache|KERNEL_EXT4_CACHE|只读卷的目录、元数据、inode 槽，按卷身份判新旧|分区或单一所有者，卷代次不能取代互斥|
|mm/dma.rs|ArenaStorage|ARENA_STORAGE|设备持有共享区间到解除共享，CPU 不得同时修改|逐平台核对缓存一致性、屏障与在途引用|
|mm/dma.rs|DmaArena|ARENA|内核持有分配账本，账本有锁，设备仍可能在途|中断处理与释放串行，完成前禁止复用页|
|mm/dma.rs|LockedMmioRegistry|MMIO_WINDOWS|启动注册设备窗口，HAL 查表|发布后冻结或保留带锁查询，禁止无保护替换|
|mm/user.rs|RecentOwnedCell|RECENT_OWNED|最近页表所有权提示依赖当前存储及页表页生存期|按核隔离，回收或换根重验，不外借可写页表指针|
|mm/user.rs|SoftTlbCell|SOFT_TLB|软件翻译按地址空间标签校验|按核隔离，硬件刷新时同步撤销软件与汇编缓存|
|perf_prof.rs|Cell|PROF|仅 perf-profile 启用，当前运行核累加|各核独立计数，停稳后归并|
|process.rs|FastFileCell|FAST_FILE_CTX|FastFileGuard 暂借文件、空间、信号和线程指针|每核发布，切换前释放，底层资源仍须受保护|
|process.rs|PipeWriteCacheCell|PIPE_WRITE_CACHE|静态描述指针按 family_gen、进程代次和 fd 代次验证|初期禁用，重开前建立可持有引用和撤销协议|
|process.rs|DirectSwitchCell|DIRECT_SWITCH_CTX|DirectSwitchGuard 指向暂停的调度栈，撤销后失效|禁止跨核交接该指针，改用可移动的已保存现场|
|syscall.rs|SingleHartUts|UTS_DYNAMIC|全局主机名、域名和长度在一次系统调用内更新|对长度和内容做一致快照，用户拷贝时不持短锁|
|user.rs|UnlinkRunAsmCell|UNLINK_RUN_CTX|单个用户片内执行延后删除，遇观察边界提交|多核先同步提交目录变更，延迟操作只用于资源释放|
|user.rs|ExpressAsmCell|EXPRESS_ASM_CTX|FastFileGuard 内的预算、页翻译与信号指针|每核独立，地址空间修改、迁移和退出时失效|
|user.rs|StatAsmCell|STAT_ASM_CTX|单次快速元数据路径缓存，受有效位约束|绑定对象代次和每核上下文|
|user.rs|SelectAsmCell|SELECT_ASM_CTX|描述符就绪检查的快速上下文|复核关闭、复用和并发唤醒|
|user.rs|ClockAsmCell|CLOCK_ASM_CTX|汇编时钟路径的临时用户映射和换算状态|按核保护目标页和临时状态，时钟基准共享|

## 汇编、可变静态量及其他隐含共享

- **仅引导核一次执行**。链接区间 `bss_start` 与 `bss_end`、`BSS_PROBE`、`DATA_PROBE` 和 `boot_stack_top` 不能由副核复用。RV 的 `__global_pointer$` 是链接符号。副核先分栈再调用 Rust，不执行全局初始化。
- **按核隔离**。RV 的 `RISCV64_TRAP_STACK`、`RISCV64_KERNEL_THREAD_POINTER`、`RISCV64_USER_ENTRY_CONTEXT`、`RISCV64_USER_FP_ENABLED`、`RISCV64_USER_FP_TRAPPED`、`RISCV64_USER_FP_SOURCE` 和 LA 的 `LOONGARCH64_TRAP_STACK`、`LOONGARCH64_USER_ENTRY_CONTEXT`、`LOONGARCH64_USER_FP_ENABLED`、`LOONGARCH64_USER_FP_SOURCE`、`LOONGARCH64_USER_PRMD` 应由本核的可信入口访问。用户 TLS 属于线程。内核不能直接信任用户 tp 或 sp。RV 的 sscratch 与 LA 的 SAVE0 是本核寄存器，但当前目标存储全局共享。
- **LA 诊断构建**。`loongarch64_refill_count` 与 `LOONGARCH64_REFILL_SCRATCH` 在非 contest 的 refill 计数路径使用。该入口不能信任用户栈。先改成本核物理暂存区或停用计数，不能只测 contest。
- **按片借用**。`ACTIVE_USER_SPACE`、`ACTIVE_CONTEXT_DST`、`USER_SPACE_BORROWED`、`USER_OUTCOME`、`STANDALONE_CONTEXT` 组成一次进入和返回协议。不能只把单个字段改成原子。上表中的汇编入口共同使用 `UNLINK_RUN_CTX`、`EXPRESS_ASM_CTX`、`STAT_ASM_CTX`、`SELECT_ASM_CTX`、`CLOCK_ASM_CTX`。只读 `EXPRESS_NON_IO_LUT` 可共享。
- **只读能力与提示**。`RISCV64_CBOZ_64`、`RISCV64_ZBB_READY` 和 `LOONGARCH64_LASX_ENABLED` 必须在启动发布后满足所有使用核。全局 `IO_WAKE_HINT` 只能是提示，不能替代等待队列。操作端点的 Rc、RefCell 与等待者槽依赖唯一执行者。
- **任务与地址空间**。task/current.rs 的身份组合、cpu.rs 的采样会话、两端 watchdog 的时限以及 user.rs 的 ActiveRoots 应随核切换。不能把两端 NEXT_ASID、ASID_GEN 或 mm/user.rs 的 PENDING_VA_ASID、PENDING_VA_LO、PENDING_VA_HI 当成原子事务。页表变更后要等远端撤权和软件翻译失效完成，页表页与数据页才能复用。memory.rs 的 pin_pool 在函数内声明静态 `POOL`，仅允许引导核初始化并发布一次。FramePool 内仍是 RefCell，地址固定不能保护分配、查询和 Drop 归还。
- **资源与异步边界**。文件描述表、打开描述、RAMFS 节点、socket、共享页和定时器区分引用寿命与可写权限。持有者退出、同址重映射和共享可写映射都要撤销旧的快捷证明。仅限制一个 mm 同时在一核运行不能阻止跨进程共享页被另一核写入。

## 配置与验证

默认 contest 保留 51H 的单核运行方式。`contest,serial-dispatch` 保留时间片及 RT 截止检查，关闭汇编 express 批处理，保留有预算上限的本线程 Rust 操作，不挂接 DirectSwitchGuard，关闭调度循环末尾的直接 I/O 对端交接和文件层的管道 COW 借页。底层借页 API 仍可独立测试。同步系统调用、循环内快速恢复、实时短扫描、页面缓存、单核身份和计时仍可用。此配置不能授权副核访问 Family。

使用 `make all FEATURES=contest` 或 `make all FEATURES=contest,serial-dispatch` 后执行 `bash scripts/dispatch-probe.sh`。该脚本复用当前内核，在每端 1、2、4 vCPU 下验证 pthread，再用单核运行目录与管道探针。启动额外 vCPU 仅验证固件配置兼容。正式性能比较只使用默认配置，在相同单核、相同计时方式下进行。

`tests/regression/test_single_hart_ownership.py` 核对手写 Sync 表、显式 static mut 及汇编直接加载的命名符号。它只覆盖源文件中可见的指定写法，无法验证宏展开、运行时互斥、地址别名和时序。新增共享入口仍须人工审查。

## Phase 54 的每核例外

上表列出的单核实现仍对应默认构建。启用 smp-boot 后，汇编的 `CPU_TRAPS` 按逻辑编号分配，固定 32 KiB 陷阱栈上方紧接 4 KiB 头部保留区。各核只使用自己的栈与头部，不构造跨陷阱的可变引用。它与 `SECONDARY_STACKS` 的 16 KiB 启动栈分离。两者生命周期都到复位，均无页保护。引导核先清 BSS，再启动副核。

- 用户返回现场、FP 启用和来源、RV 的 FP 陷入标志、LA 的 PRMD 由 arch/local.rs 的 Header 承载。各核进入 Rust 前安装内核 tp。用户陷入时只能从 sscratch 或 SAVE0 交换得到的可信栈定位 Header，再经保存的上下文恢复内核 tp。禁止用用户态 tp 推断逻辑核号。用户现场指针的借用时限与 Phase 52 相同。
- task/current.rs、cpu.rs、两端 watchdog 的所有权和截止时间、快速检查计数按核索引。时钟频率、时间基准和已发布的硬件能力保持共享。每个字段的原子性不能解决迁移时的一致性，仍要求发布和消费期间禁止迁移。
- 启动中断向量只在物理寻址、无用户任务和无锁等待阶段使用。中断入口不调用 Rust，计数器仅由本核汇编修改。用户运行前引导核关闭启动中断并恢复常规入口，副核仅接受停机唤醒。共享的 ACTIVE_USER_SPACE、Family、页表与设备仍只允许引导核访问。

详见 [Phase 54](../stages/2026-12-30-phase54-local-irq.md)。
