# 内核分阶段设计

2026-12-30 标量 `pread64(67)`/`pwrite64(68)` 慢路径对齐 Linux 语义（见 [定位文件 IO 更新](design/positioned-io.md)），并发布 [2027 全国赛开发路线图](roadmap-2027-national.md)。

2026-12-30 [Phase 54](stages/2026-12-30-phase54-local-irq.md)。[每核状态边界](design/single-hart-ownership.md) 和启动中断验证。普通调度仍只在引导核运行。

2026-12-30 [Phase 53](stages/2026-12-30-phase53-secondary.md)。双架构副核分栈、逻辑编号与上线停驻协议。调度和回收仍由引导核独占。

2026-12-29 [Phase 52](stages/2026-12-29-phase52-dispatch.md)。[单核执行权和对象生存期](design/single-hart-ownership.md) 记录实时扫描、用户进入、事件分类、结算与回收边界。

2026-12-29 [Phase 51](stages/2026-12-29-phase51-vm-pipe.md)。原工作区接入 49G 和 50K。匿名与堆缺页复用末级页表提示，管道以私有页保护验证重复传输，保持单核约束。

2026-12-28 [Phase 50](stages/2026-12-28-phase50-ramfs-paths.md)。目录表限额回收、路径跨页验证与同级目录查找。保留多核与缓存占用边界。

2026-12-28 [Phase 49](stages/2026-12-28-phase49-ramfs-anon.md)。RAMFS 按实际删除数量维护索引，匿名缺页复用页记录定位并在发布前清零。

2026-12-27 [Phase 47](stages/2026-12-27-phase47-total.md)。软件页记录块改为 256 KiB，硬件末级表仍覆盖 2 MiB。大堆按需预留记录，统一启动器分配策略，扩大内核启动栈并保留保护页。

2026-12-27 [Phase 46](stages/2026-12-27-phase46-ramfs-fault.md)。RAMFS 只对已不可观察的节点省去两次属性写入。保留缺页与写时复制原有查找顺序，堆页偏移索引经虚址核对后使用。未保留末级表缓存。

2026-12-27 [Phase 44](stages/2026-12-27-phase44-exec-stack-ramfs.md)。exec 仅复制单页内有终止符的私有字符串前缀，其他情况回退逐字节读取。堆批分配按独占连续帧清零后再映射。RAMFS 末项取出后跳过空槽析构。初始栈保留立即映射。

2026-12-27 [Phase 40 定时中断边界与缺页处理](stages/2026-12-26-phase40-timer-and-prefault.md)。双架构已撤除定时采样驱动的用户循环卸载及其写保护缓存。普通时钟中断保留用户 PC，任务调度、信号与预算按原约定处理。匿名页按相邻物理段清零。下文 Phase 39 描述仅记录历史行为。

2026-12-26（Phase 26–39 架构演进总览，最新官网 Run 22 `74aaec8` 实测 `2815.1168` 有效成绩第 1 名）：统领全系统的架构设计与演进分析见 [操作系统设计与分析文档](Gensokyo-设计与分析.pdf)，完整分阶段索引见 [文档资产维护指南](documentation.md)。核心增量包括：Phase 26–32 应对官网 `-icount` 确定性时钟的纯汇编时钟/身份/零设备与非对齐单趟 COW 管道；Phase 33 Fat LTO + `opt-level=3`、盒装池化 UDP COW 赠予与 `libctest-musl` `217/217 × 2` 恢复；Phase 34–36 两级惰性虚存（`AnonVmas` + 2 MiB `PageChunks` + `SharedFileVma` + `RoVma`/`RoSegment` + `GNU_RELRO` 提升）、4 路顺序 `Ext4PageCache`、零拷贝 COW `read()`、纯汇编 `stat*`/`pselect6`/`sig*`/`futex`/8 KiB `write` 与 LA64 `cyclictest-musl` 兼容层；Phase 37–39 动态自检 RV64 `Zicboz`/`Zbb`/`Sstc` 与 LA64 `LASX` + `PWCL_48/PWCH_48` `lddir`/`ldpte`、`DEMAND_ZERO_PAGE`、64 帧批分配、RAMFS `Inline3` + 对象池 + `.Ltry_express_fs_leaf`、纯汇编空管道写/`PIPE_WRITE_CACHE`、陷内直切全家桶、Express Socket，以及 [Phase 39 机制 3](stages/2026-12-26-phase39-m3-snapshot-memoization.md) 硬件 `W=0` 写保护洁净页只读快照记忆化与纯指令语义循环卸载（`loop_offload.rs`）。

2026-12-14 [Phase 25 lmbench](stages/2026-12-14-phase25-lmbench.md) 的单核快速调用片段内只缓存文件解析及固定就绪类别。身份表按使用范围扫描，管道重试保留复制成功后消费的规则。未更改用户 ABI。

2026-12-14 [性能候选的设计与限制](stages/2026-12-14-phase19-24.md)涉及稀疏描述符表、映射查找、驻留峰值、futex 和实时调度。仅 perf-profile 构建统计环回流字节去向。

2026-11-26（Phase 2c：双架构时间片抢占调度、`SYS_MADVISE (233)` 与超时现场诊断，未提交）：见 [preemption-madvise.md](design/preemption-madvise.md) 与[时间片抢占与 `libctest` 基线阶段](stages/2026-11-26-preemption-libctest.md)。在 [process.rs](../kernel/src/process.rs)（`#[cfg(feature = "disk-suite")]`）将多就绪线程 `10 ms` 时间片抢占与 `ClockSleeping`/`FutexWaiting`/`Polling` 截止点并入 `watchdog::publish_alarm`（`current_fatal` 仅保留 `ITIMER_REAL`），保持单核非抢占式内核不变；在 `#[cfg(all(feature = "disk-suite", feature = "syscall-audit-detail"))]` 下新增超时线程 `report_timeout_threads`；在 [syscall.rs](../kernel/src/syscall.rs)/[mm/user.rs](../kernel/src/mm/user.rs)/[mm/user_vm.rs](../kernel/src/mm/user_vm.rs)/[file.rs](../kernel/src/file.rs) 实现 `SYS_MADVISE (233)`（含 `UserPage::anonymous` 区分与 `MADV_DONTNEED` 私密匿名页清零），彻底消除 RV64 `/musl/libc-bench` 的 `158` 次 `233` 未支持调用。

2026-11-26（Phase 2b：可扩展用户虚存、按需栈增长与 `/proc/self/smaps` + `readlinkat`，未提交）：见 [vm-scaling.md](design/vm-scaling.md) 与[虚存扩展与 `libc-bench` 通关阶段](stages/2026-11-26-vm-libcbench.md)。在 `disk-suite` 下将内核堆扩容至 `8 MiB`（`2 MiB` 保留给 `heap-probe` 与宿主单测）、用户堆/映射上限提至 `64 MiB`（`MAX_VM_PAGES = 49152`）并迁至 `O(log P)` 二分 `owned_page`、`mmap_cursor` 间隙查找、惰性 `UserHeap` 预约及就地页表更新（仅 `user-probe` `vm_table_budget` 保留影子检查）；接通双架构 `[STACK_GROW_LOW, USER_VA_END)`（`8 MiB`）`UserEvent::PageFault` 按需用户栈增长，并实现 `/proc/self`、`smaps` 映射内存统计与 `SYS_READLINKAT (78)`（`/proc/self`、`/proc/self/exe`、`/proc/<pid>/exe`）。实证使双架构 `/musl/libc-bench` 全 27 项子测 `exited=0`，双架构 `/glibc/libc-bench` 清零 `unsupported=0` 并推进过 6 项 `b_malloc_*`。

2026-11-26（Phase 2a：`Process` / `Thread` 显式拆分与 `CLONE_THREAD`，未提交）：见 [threads.md](design/threads.md) 与[线程与 `libc-bench` 基线阶段](stages/2026-11-26-threads.md)。将单体 `Task` 拆分为共享进程槽（`64`，持有地址空间/FD/动作级信号/`rusage`）与执行线程槽（`128`，持有独立 `tid`、`UserContext`、`ThreadSignals`、`ThreadState` 与 `own_cpu`），接通双架构 `CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD`（`clone`/`clone3` `CLONE_SETTLS`、`GETTID=178`、`TKILL=130`/`TGKILL=131`、`SYS_EXIT` 退线程含 `robust_list`/`clear_tid` 物理 futex 唤醒、`SYS_EXIT_GROUP` 全组清理及 `execve` 兄弟清理+信号掩码保留），同时保留默认 8 组入口与 `libc-bench` 原盘实测基线约束。

2026-11-26（默认 BusyBox/Lua 集成与 `sysinfo` 内存对账，未提交）：补齐 Linux LP64 `SYS_SYSINFO (179)`（[sysinfo.rs](../kernel/src/sysinfo.rs) / [process.rs](../kernel/src/process.rs)）并在 [procfs.rs](../kernel/src/fs/procfs.rs) 每次 `Family::refresh_proc` 时按 `FramePool` 实时刷新 `/proc/meminfo`，彻底消除 `musl`/`glibc` BusyBox `free` 的 `0`/未初始化栈垃圾数值；在 [boot_plan.rs](../kernel/src/boot_plan.rs) 新增 `bind-group`/`bind-group-file` 组作用域只读绑定，在 [console.rs](../kernel/src/console.rs) 分离 `console::protocol` 与 `kernel: ` 前缀日志环，并将 `busybox-{musl,glibc}` 与 `lua-{musl,glibc}` 接入双架构默认 `boot-plan*.conf`（与现有 `basic`/`ltp` 构成完整 8 组）。实证见[默认 BusyBox/Lua 阶段记录](stages/2026-11-26-default-busybox-lua.md)。

2026-11-26，RAMFS 将文件页交给帧池，FD I/O 与共享映射使用同一份分页载荷。原盘兼容链增加挂载表、内核日志与 QEMU virt RTC，原盘计划用只读文件绑定提供 BusyBox applet 路径。[RAMFS 帧后端](stages/2026-11-26-ramfs-frames.md) [BusyBox 兼容阶段](stages/2026-11-26-busybox-compat.md)

2026-11-26（Phase 1b，未提交），复用流式 ELF 装载器执行带参数的 boot-plan 命令，并为 `execve` 增加有界 shebang。原盘定位后合并 ext4 的 4 KiB VirtIO 读，接入 shell 需要的 `wait4` 选项和 RAMFS 时间戳、目录项改名语义。设计和实际观测见[BusyBox/Lua 原盘记录](stages/2026-11-26-busybox-lua.md)。

2026-11-26（Phase 1a，未提交增量）：打通[流式主 ELF 加载器](stages/2026-11-26-streaming-elf.md)并放宽启动页上限：在 [user_elf.rs](../kernel/src/user_elf.rs) 新增 `ImageSource::{Memory, File}` 与 `run_file()`，将 [disk_elf.rs](../kernel/src/disk_elf.rs) 与 [process.rs](../kernel/src/process.rs)（`execve`）统一迁至 `parse_image_from` + 可复用 `4 KiB` 暂存页流式映射物理帧，彻底移除主 ELF 的整文件 `Vec<u8>` 堆占用；流式文件上限提升至 `16 MiB`（`initrd` 保持 `1 MiB`），双架构 `MAX_STARTUP_PAGES` 提升至 `2048`（`8 MiB`），覆盖官方盘 `1.39–5.89 MiB` / 最多 `814` 页的静态 `busybox`/`lua` 二进制。已更新 [elf-runtime.md](design/elf-runtime.md)。

2026-11-26（Phase 0，`c7b28fc` 官网基线后未提交增量）：将 [单次 ITIMER_REAL](design/la64-itimer.md) 从 LoongArch64 独占扩展到 RV64/LA64 双架构统一支持（`#[cfg(feature = "disk-suite")]`），在 [arch/riscv64/watchdog.rs](../kernel/src/arch/riscv64/watchdog.rs) 通过 SBI `TIME` 复用意图相同的 `ALARM_DEADLINE`/`CURRENT_FATAL_ALARM` 与 `TimerInterrupt` 三态分流，更新 [arch/riscv64/trap.rs](../kernel/src/arch/riscv64/trap.rs)（仅预算超时打印 `watchdog trap stack:`、`PollAlarms` 原样让出上下文、系统调用返回前核对致命闹钟）与 [arch/riscv64/time.rs](../kernel/src/arch/riscv64/time.rs)（`wait_until()` 响应闹钟）。双架构共享 `kernel/src/itimer.rs` 与 `Process` `real_timer` 生命周期；`c7b28fc` 官网基线已确认总分 `448.410007155637`（四组 `basic 92`、`ltp 113`）。证据见 [官网评测与 Phase 0 阶段记录](stages/2026-11-26-official-eval.md)。

2026-11-25（LA 原 `futex-core`）：新增 [`MAP_SHARED | MAP_ANONYMOUS` 共享匿名映射与跨进程 futex](design/shared-anon-futex.md)：在 [mm/user.rs](../kernel/src/mm/user.rs) 与 [mm/user_vm.rs](../kernel/src/mm/user_vm.rs) 新增 `MemoryBacking::SharedAnonymous` 与 `UserFrame::SharedAnon(Rc<OwnedFrames>)`，由 `FramePool` 分配并清零物理页帧，仅在固定 `2 MiB` 堆保留 `Rc` 控制块，于 `fork_copy_inner`（常规与堆页两条分支）共享同一物理页并在最后一次 `munmap`/`Drop` 释放归还；同步开放 [file.rs](../kernel/src/file.rs) `flags & 0x20 != 0 && flags & 3 == 1`（保留 `MAP_SHARED_VALIDATE` 返回 `-95`），使 `mprotect`（包括 `PROT_NONE` 保留与权限升级）、`msync` 与 `futex(98)` 物理共享键无需任何特判即可跨 `fork()` 协同工作。证据见 [`futex-core` 阶段记录](stages/2026-11-25-futex-core.md)。

2026-11-24（LA64 Stage 3，Gemini）：新增[LoongArch64 用户浮点、定时器看门狗、`contest` 解锁与 `SYS_statx`](design/la64-stage3.md)：保留 PLV0 `loongarch64-unknown-none-softfloat`（`CSR_EUEN = 0`）隔离的同时，为 PLV3 用户态开放硬件标量浮点（`EUEN.FPE = 1`, `SXE/ASXE = 0`），扩展 `528 B` `UserContext` / `576 B` `TrapFrame` 覆盖 `$f0..$f31` + `$fcsr0`（含入核清 `EUEN=0`、`.Lresume`/`resume_user` 恢复、`unwind` 擦除及 `fork` 隔离）；新增单所有者 LA64 核心定时器看门狗（[arch/loongarch64/watchdog.rs](../kernel/src/arch/loongarch64/watchdog.rs) `TCFG 0x41`/`TICLR 0x44`/`ECFG.TI`/`loongarch_oneshot_tcfg` 及仅在限时运行时置位 `PRMD.PIE=1` 的动态 `LOONGARCH64_USER_PRMD`）；通过 [block_device::open_block_device](../kernel/src/block_device.rs) 打通 LA64 PCI `disk-elf`/`disk-suite`/`contest` 链路；并新增跨架构 Linux **`SYS_statx` (`291`)**（[fs/metadata.rs](../kernel/src/fs/metadata.rs) `statx_bytes` 与 [file.rs](../kernel/src/file.rs) 共享 `stat_at_target` 分发）。证据见[LA64 Stage 3 阶段记录](stages/2026-11-24-la64-stage3.md)。

2026-11-24（LA64 Stage 2，Gemini）：新增[LoongArch64 PCIe ECAM、VirtIO-PCI 块驱动与只读 ext4](design/la64-pci.md)：实现 DTB `pci-host-ecam-generic` 主桥有界解析（`BootInfo::pci_host`）与内存重叠拒绝、高半区 `PGDH` 独占 ECAM/BAR 非缓存映射（`0xffff_ff80_0000_0000` / `0xffff_ff80_4000_0000`，`MAT=0`、`U=0`、`NX=1`，彻底避开 `PGDL` `INTERPRETER_BIAS = 0x2000_0000`）、`GensokyoHal` 故障关闭 `MmioRegistry`（`MAX_MMIO_WINDOWS = 8`）、零 `virtio-drivers` 依赖 Bus 0 只读发现（[arch/loongarch64/virtio.rs](../kernel/src/arch/loongarch64/virtio.rs)），以及不修改 `vendor/` 的 VirtIO-PCI 块驱动（[arch/loongarch64/block.rs](../kernel/src/arch/loongarch64/block.rs)：`Command=0` BAR 分配与传输建立、`FencedTransport` `dbar 0`＋保留 `VIRTIO_F_VERSION_1`、2-record 队列 DMA 对账、单设备声明与 `Stuck`/超时保留），并在 LA64 打通 `virtio-probe`、`block-probe`/`block-budget`/`block-timeout`、`ext4-probe` 与 `ext4-file-probe`（保持 `disk-elf`/`disk-suite`/`contest` 仍限于 `riscv64`）。证据见[LA64 Stage 2 阶段记录](stages/2026-11-24-la64-pci.md)。

2026-11-24（LA64 Stage 1，Gemini）：新增[LoongArch64 用户态、直映与时钟基线](design/la64-user.md)：完成 `PGDH` 高半区直映（`DIRECT_MAP_BASE = 0xffff_8000_0000_0000`）＋ `METADATA_MIN_ADDR = Some(0x8000_0000)` ＋ `copy_leaves` 高半区修复、无 `$sp` `TLBRSAVE` 软件 refill、`cpucfg`/`rdtime.d` 时钟（`100 MHz`）、`EUEN=0` PLV3 整数用户现场与 `SAVE0` 16 KiB trap 栈隔离，并解除 `user`/`elf`/`syscall`/`process`/`user_elf`/`main` 对 LA64 `user-probe`/`user-elf` 的门禁（保持 RV 独占磁盘/PCI/`watchdog` 门禁及 `loongarch64/paging-noexec` QEMU 10.0.2 XFAIL）。证据见[LA64 Stage 1 阶段记录](stages/2026-11-24-la64-user.md)。

2026-11-24（Gemini）：新增[分散向量读设计与 LA64 优先级评估](design/readv.md)：接通 RV64 `SYS_READV=65`、`IovSnapshot`（8 项栈内快路径+有界堆快照）、共享 `f_pos` 推进、管道零堆分配阻塞与部分 `discard` 保留前缀；同时明确评估建议下一主线转入 LA64 用户态/PCI 独立打通。证据见[readv 阶段](stages/2026-11-24-readv.md)。


2026-11-24新增[定位文件IO](design/positioned-io.md)：pread64/pwrite64直接传递显式位置，复用真实后端与写入暂存，dup/fork共享f_pos不变；Linux append差异、管道能力/访问错误、signed范围与有界copy事务单列。原LTP基线及最终证据见[本轮阶段](stages/2026-11-24-positioned-io.md)。


2026-11-24新增[CPU记账/times](design/cpu-accounting.md)：Task原始tick、USER_HZ读取时换算、单hart U/S边界采样、fork零/exec保留与wait单次累计。纯等待不计入进程，现有S态轮询sleep实际耗CPU计S；Rust边界误差与SBI/QEMU限制明确记录。证据见[times阶段](stages/2026-11-24-times.md)。


2026-11-23新增[execve事务设计](design/exec.md)：同PID/限额/组会话的映像替换、有界argv/env、复用ELF/PT_INTERP候选准备与失败RAII，成功后CLOEXEC/捕获信号/旧thread注册和上下文重置。boot诊断不进入用户exec输出；原盘/原checker收口以[阶段证据](stages/2026-11-23-exec.md)为准。


2026-11-23新增[每任务NOFILE](design/nofile.md)：真实soft/hard、fork/peer/zombie元数据、raw163/164/261，以及FD分配数字边界。验证错误不改限；old copyout EFAULT保留已提交值。阶段实证见[本轮记录](stages/2026-11-23-nofile.md)。


2026-11-23新增[有界getrandom](design/getrandom.md)：复用trusted boot流，任意长度与AT_RANDOM混读的耗尽原子性，256B短读、真实无seed等待/清理；新增LTP core/random固定profile。实际证据见[阶段记录](stages/2026-11-23-getrandom.md)。


2026-11-23（Antigravity）：新增[ELF 生命周期收口与 fork ENOMEM 定位](design/elf-lifetime.md)，接入 `PageError::OutOfMemory`、`Heap::peak_used` 与 `ForkFailures` 遥测实证定位堆元数据瓶颈，并将主 ELF / `PT_INTERP` 解释器原始缓冲改在映射后、进 `Family::run` 前按阶段释放；未调大 `2 MiB` 堆常数。实证与全量对照见[ELF 生命周期阶段](stages/2026-11-23-elf-lifetime.md)。

2026-11-23：新增[进程组/会话与内核监督者](design/job-control.md)，统一PID/PGID/SID保留、收养与组wait、sig0/SIGKILL以及只读真实pid_max。其他信号仍明确拒绝，非完整job control。阶段实证见[本轮记录](stages/2026-11-23-job-control.md)。


2026-11-23：新增真实 RAM 文件 MAP_SHARED，见 [共享 VM 设计](design/shared-vm.md) 与 [阶段证据](stages/2026-11-23-shared-vm.md)。canonical 页、fork 和 fd IO 共用字节；映射存续期改变 EOF 明确 EBUSY，shared-anonymous/磁盘共享仍未实现。


2026-11-23当前：[所有权/FD与SIGPIPE接手复审](design/ownership-fd.md)、[源码快照/实际验收](stages/2026-11-23-ownership-fd.md)。FP/ABI保留Antigravity贡献，Codex修pending并推进元数据/FD；当前LTP共同阻塞为MAP_SHARED，不能假作私有拷贝。

最新（2026-11-23，未提交）：[动态链接与 POSIX 兼容增量设计](design/abi-compat.md)、[阶段验收与 LTP 再验证](stages/2026-11-23-abi-compat.md)。已完成 `newfstatat` `AT_EMPTY_PATH=0x1000`、`ioctl`（`-ENOTTY`/`-EBADF`）、只读 `/proc/meminfo`（零 per-lookup 分配、`meminfo_len` 长度一致）、每任务信号掩码/动作（`134=rt_sigaction`、`135=rt_sigprocmask`、`fork` 继承与 `SIGPIPE` `-EPIPE`）、`sched_getaffinity`（`123`）、`clock_gettime`（`113`）、`prlimit64`（`261`）、`writable-root` 预建 `/tmp` 及 `clone` `PARENT_SETTID`/`CHILD_CLEARTID`/`CHILD_SETTID` 事务性回滚；`run.CLVMSN8o`（`abi-check`）/ `run.UAh9cp91`（`persistent-check`）/ `run.rLFWu9JD`（`smoke`）全通过，6 项 LTP 中 `/musl/ltp/testcases/bin/exit01` 与 `/glibc/ltp/testcases/bin/exit01` 均已 **`exited=0`**（`exit01 1 TPASS`，`ltp_pass_count=null`），`getpid01`/`getppid01` 推进到 `tst_tmpdir.c:287 chown(...,-1,-38): ENOSYS`；固定原始盘保持 RV 两组各 **25/6/1**（`run.88259493`）。下方 `2026-11-22` 处按当时记录保留，并在此纠正当时把 `135` 误记为 `rt_sigaction`（实为 `134=rt_sigaction`、`135=rt_sigprocmask`）。

前序（2026-11-22，未提交）：[RISC-V 用户浮点现场](design/fp-context.md)、[阶段验收与 LTP 再探针](stages/2026-11-22-fp-context.md)。RV64 已支持完整用户 `f0`–`f31` / `fcsr` 初始化、保存恢复、`fork` 继承与进程/S 态 trap 隔离；6 个 LTP ELF 均已越过 `cause=2` 浮点启动异常（`musl exit01` 输出 `TPASS` 并因未实现 syscall `135`［当时误记为 `rt_sigaction`，实为 `rt_sigprocmask`］以 `Exited(4)` 退出，`getpid01`/`getppid01` 缺 `/proc/meminfo` `TBROK`，`glibc` 3 项推进到动态链接器 `libc.so.6: cannot stat shared object: Invalid argument` `Exited(127)`），固定原始盘保持 RV 两组各 **25/6/1**。下方历史条目的“最新”均为当时快照。

历史快照：[pipe与阻塞恢复/完成事件配额](design/pipes.md)、[原盘25/32及LTP早期证据](stages/2026-11-22-pipes.md)。彼时 6 个 LTP ELF 止步于 U 态 `FS-off` 浮点启动异常（现已解决）。下面24/32等“最新”仅为对应历史快照。

最新默认配置：[跨程序增量命名空间](design/root-namespace.md)、[原始盘24/32验收](stages/2026-11-22-root-namespace.md)。原盘不改，新增RAM文件跨程序/组保留，目录身份/别名保持；每程序检查页/任务，heap在namespace Drop后完整检查，不伪称每程序heap相等。下方可写/tmp等“当前”表述属于此前阶段。

当前用户链：[可写文件 syscall](design/writable-files.md)、[验收快照](stages/2026-11-22-writable-files.md)。真实RV程序已使用创建/写入/截断/删除、fork共享挂载与open-unlink；显式开发feature每程序族持有/tmp，默认比赛仍只读，不把临时策略冒充跨程序持久或root可写。

当前新增工作：[有界 RAMFS 与统一 VFS 节点](design/bounded-ramfs.md)、[阶段证据](stages/2026-11-22-bounded-vfs.md)。完成稳定元数据、可失败分配、配额与 open-unlink 生命周期、显式挂载路由及 FD 节点重构；默认用户路径仍只读。原包不改的[移植基线](design/ported-ramfs.md)保留为前一阶段；后续仍需可写 syscall、用户探针与跨程序挂载持有量统计。

当前推进：[线程登记与退出清理](design/thread-exit.md)。真实任务登记、有界用户内存robust遍历和退出生命周期。没有共享线程/futex/PI支持；原盘两组各19/32通过、unknown0和资源平衡；完整证据见[阶段审查](stages/2026-11-22-thread-exit.md)。

最新：[页粒度私有VM事务](design/vm.md)与[受信启动熵/AT_RANDOM](design/startup-random.md)已实跑，230门及旧相关回归保持。原盘66程序进入main路径，匹配tag的原checker两组各19接受，但启动96/99尚未实现，工程状态unsupported，不能据此宣布可提交或平台成绩。下一步真实登记/退出清理；历史0执行/mmap缺失段落按快照保留。

动态后续已按原盘证据接通[PIE/实际解释器/auxv](design/elf-runtime.md)，227宿主、独立chain/回滚/向量写及旧相关回归保持。原盘66次均已进入解释器；版本元数据语义改为明确RV/Linux兼容目标与自身版本分离，当前真正阻塞为匿名mmap/TLS分配，仍全部exit127、无原盘完成或分数。下一阶段按拥有型VMA/回滚推进，不返回虚假映射地址。

11/20最新：[真实metadata/目录](design/file-metadata.md)经220宿主与服务器探针/源夹具19/32验收；但[官方原盘](platform-image-audit.md)首次实际启动66个ELF全因NotExecutable拒绝。已有源夹具为静态适配，原盘核心是ET_DYN/PT_INTERP；下一优先级为通用ELF/解释器/启动ABI，不以修改官方程序或输出掩盖差异。当前绝非已具备真实原盘得分。

2026-11-20文件后续：[FD与共享打开描述](design/files.md)已接kernel-root文件事件、真实只读open/read/seek、dup/close与cwd，默认磁盘basic现17通过/14失败/1fault、全部运行。215宿主和磁盘FD/资源回收证据已核；写/create、stat/getdents/exec/pipe仍缺失，LA0/LTP未验。旧“无FD/12项”仅为阶段历史，不代表最新范围。

2026-11-19进程后续：[独立地址空间的进程族](design/process.md)已实现真实fork/clone、exit/wait及有界协作调度，六进程用例与原核心六项分别通过。此前“无fork/调度”等是历史阶段边界；当前仍无exec/FD、抢占调度、LA用户态或LTP。强化故障/族预算与32项新里程碑以该模块实际追加证据为准，不混用快照。

2026-11-19进程前置：[拥有型用户现场](design/user-context.md)已分离非终止事件，真实返回内核root再恢复同一context，SP0与64槽、预算/载荷/资源和原回归已验；未有父子进程/多任务队列。服务器运输替代不改变内核验收标准，见native-transport.md。

2026-11-19稀疏后续：[普通文件洞读取](design/ext4-ro.md)已通过真实字节对照及211项，保持目录和错误路径；32项现均实际进入用户态，仍6支持通过，下一步是实际进程/文件机制。没有扩大LA/LTP/平台声明。

2026-11-19最新：[默认配置组入口](design/boot-plan.md)已接make all、组协议与双启动；同源码过滤构建通过。完整basic首轮[失败清单](basic-baseline.md)含合法稀疏文件拒绝与弱checker通过但机制未实现，不能用表面输出扩大支持范围；LA/LTP/平台资产仍未完成。

2026-11-19后续：[RV执行预算](design/watchdog.md)已在可选suite处理无ecall/用户SP0死循环及超长S态轮询，并保持借用释放和根切换顺序；不等于调度或S态抢占，正式默认启动/LA用户态/LTP未完成。

2026-11-19新增[串行磁盘程序入口](design/disk-suite.md)：可选disk-suite通过同机六例及拒绝/真实故障后的资源回收，原/init/initrd回归保持。不是调度器/shell/正式默认入口；完整smoke与LTP未执行，LA仍无用户态。

当前已审查进展为RV官方6/32、LA0/32，包含身份、uname、用户brk与时钟/nanosleep，详见第九阶段。以下按依赖记录设计；早期“尚未实现”仅描述该阶段边界。固定RV设备发现、只读扇区与有界DMA失败处理见[块设备接入](design/block.md)，有界ext4路径/文件见[只读格式层](design/ext4-ro.md)。2026-11-19已追回并独立复核六例各自从磁盘执行，完整smoke未收口；默认产物尚不能执行正式测试盘，差距见[提交验收](submission-readiness.md)，分层验证入口见[测试循环](testing-cycle.md)。getppid实跑失败，没有新增通过项或LTP结果。

## 第一阶段：物理地址空间中的启动

## 范围

一颗 CPU、关闭中断、不启用分页、不使用内核堆。先验证固件/模拟器 → 汇编入口 → Rust → 串口 → 关机这一条路径。物理页分配在后续启动阶段初始化；此版本不声称具备 Linux ABI 或通过比赛用例的能力。

两个架构共用一个 kernel package、链接模板、Rust 入口和控制台格式化；架构模块处理入口、异常、启动信息及平台 UART/关机。纯算法拆为同包 library 供宿主测试，不另建大量 crate 或可插拔 HAL 框架。

## 内存布局与不变量

- 两种 QEMU virt 的物理入口均选 `0x80200000`。RISC-V 由默认 OpenSBI 进入 S 态；LoongArch 由 QEMU 直接加载 ELF，在其高内存窗口执行。
- LoongArch 这里使用物理地址，并未使用 `0x9000...` 的直接映射虚拟地址。后续打开 MMU 时需要重新设计虚拟地址布局。
- LOAD 段按 text RX、rodata R、data/BSS/启动栈 RW 划分；目前尚无页表，ELF 标志本身不等于已由硬件执行内核页权限隔离。
- `bss_start..bss_end` 只包含待清零数据。64 KiB 启动栈位于单独段，Rust 清 BSS 时不会清掉正在使用的栈。
- 进入 Rust 前，栈顶符合 ABI 对齐要求，中断关闭。RISC-V 还初始化 gp 并明确关闭分页；LoongArch 设置 PLV0 和直接地址模式。
- 两个可写 usize 探针分别位于 BSS 和带初值的 data 中，通过裸指针 volatile 访问保留实际存储和读写。此处没有并发，不需要原子操作；不能据此将后续并发共享状态改用非原子访问。
- 清零前先确认 BSS 范围包含探针且不覆盖当前启动栈，再把探针写成非零值并读回，执行清零循环后验证结果为零。这样可以排除 ELF 加载器预先清零带来的假通过。data 探针的初值也通过实际内存读取检查。
- 启动时还断言栈大小为 64 KiB、关键地址顺序正确；开发者增加的布局输出保留，便于观察实际地址。
- 控制台直接轮询 16550 UART，无分配、无锁，只允许当前单 CPU 且关闭中断的启动阶段调用。

## 关机与错误

RISC-V 使用 SBI SRST。LoongArch 使用 QEMU virt 的 ACPI GED sleep-control 寄存器。若关机调用返回，CPU 原地停驻，由外部启动检查的超时判定失败。

LoongArch GED 不能携带失败原因；实际镜像中 RISC-V 的主动 panic 也以 QEMU 状态 0 退出。因此 panic 检查同时检查串口中的实际 panic 信息，不能只依赖宿主退出码。普通启动检查则要求状态 0、BSS/data 检查通过、正确的架构标记、成功标记、关机标记以及没有 panic。

清 BSS 后安装 trap vector，内核同步异常可以进入现场记录与关机路径。清 BSS 前、无效栈或保存现场时发生的二次异常仍可能超时。单核多 hart 启动尚未验证，启动脚本固定 `-smp 1`。

启动自检特性 `boot-skip-bss-clear` 故意跳过清零循环，用于证明非零探针会触发 `BSS clearing failed`，不会输出启动成功。它只用于内核自检，不识别比赛程序或伪造测例结果。smoke 结束后重新生成默认特性的正常 ELF。

## 构建与验证边界

工具链固定为镜像内已有的 nightly-2025-05-20，使用预编译的 core 与 compiler_builtins，没有引入第三方 crate。构建不需要 rust-src、不在线安装目标、不下载依赖。

远程任务使用全新源码快照和独立产物目录，共享 target 缓存。当前通过启动日志检查程序是否真正进入 Rust，并用独立 panic 构建检查故障路径。正式比赛前仍需干净缓存重建、实际评测命令和磁盘设备测试。

## 双架构兼容边界

内核自身采用整数 ABI：RISC-V `riscv64imac-unknown-none-elf`、LoongArch `loongarch64-unknown-none-softfloat`。入口明确保持 FPU 关闭。早期代码没有保存浮点现场，不能使用允许编译器生成浮点指令的目标来隐含依赖它。LoongArch 使用官方 soft-float 目标，避免仅关闭 ISA 特性却继续声明 LP64D ABI。

此选择不规定用户态 ABI。以后运行 RV LP64D 或 LA LP64D 程序时，syscall 参数仍通过整数寄存器和用户内存传递；但内核必须正确初始化用户态 FPU 权限，保存/恢复浮点寄存器及控制状态。跨架构的 syscall 参数、结构体和信号帧布局仍需分别核对。引入 C 内核组件时，也必须使用匹配的整数 ABI 构建，不能直接链接用户态硬浮点库。

两个入口目前都链接在物理 `0x80200000`，值分别在 build.rs 的架构分支中定义。在 RV virt 这是 RAM；在 LA virt 是从 `0x80000000` 开始的高内存窗口中的一部分。LA 低地址 RAM 为 256 MiB，超过部分映射到高内存窗口，不能把整个物理内存当作从内核基址开始的一段连续空间。后续需要设备树/启动信息驱动的内存发现与保留区处理。

当前地址只约束物理启动，不固定后续虚拟地址方案。RISC-V 的页表/PTE、TLB 刷新与 LoongArch 的页表配置、直接映射窗口和 TLB refill 路径应各自在 arch 内实现；共同的映射区间和物理页分配策略可以共享。不会将 Sv39 的层数、PTE 位定义或地址掩码当成两架构通用规则。

trap 入口、现场结构与异常寄存器同样分架构实现。QEMU RV 的 VirtIO MMIO 与 QEMU LA 的 PCI 设备发现/传输也属于不同平台路径，不因 UART 已工作而视为已支持块设备。当前模块里的 UART/GED 常量仅适用于 QEMU virt；VisionFive 2、2K1000LA 等实板还需要独立适配，未进行实板兼容性声明。

当前已验证：QEMU 10.0.2、单核、512 MiB / 1 GiB / 2 GiB、release/debug 正常启动；两架构 panic 和 BSS 清零反向测试；最终 ELF 的机器类型、整数 ABI、物理入口和非 W+X LOAD 段。ELF 段检查不等于硬件页权限隔离已实现。尚未验证：MMU、用户态、SMP、设备 I/O 或完整 Linux ABI。

## 第二阶段：致命同步异常

初始化顺序为清 BSS → 安装架构入口 → 输出启动与布局信息。RISC-V 使用 stvec Direct 模式；LoongArch 使用 EENTRY，清 ECFG 选择 VS=0 的统一入口并屏蔽本地中断。全局中断仍关闭。

硬件不会替内核保存全部通用寄存器。两个 trap.S 在有效的当前内核栈上分配 16 字节对齐的现场，先保存所有整数寄存器，再用已保存的临时寄存器读取 CSR，最后将现场指针交给 Rust。原 SP 由现场地址加帧大小还原，保存的不是调整后的 SP。RISC-V 现场包含 sstatus/sepc/scause/stval；LoongArch 包含 ERA/ESTAT/BADV/PRMD/CRMD/ECFG。

两个现场结构均为 repr(C, align(16))，汇编 CSR 偏移和帧大小由 Rust 的 offset_of!/size_of 提供，避免两处分别维护结构布局。GPR 按硬件编号保存，slot 0 为零寄存器，SP 的槽位分别是 RV x2 和 LA r3。结构刻意保留架构差异，没有预设一份用户态/调度通用现场。

Rust 处理器解码异常原因、打印原始 CSR 和全部 32 个 GPR 槽位，随后关机。非法指令、断点的 trap value 不统一称为故障地址：stval 可能表示指令内容，BADV 对不同异常的意义也不同；只有已识别的访存类原因才输出 fault-address，其他原因标记 not-applicable。原始寄存器值始终保留。

公共 AtomicBool 防止进入 Rust 报告后再次递归格式化，二次报告直接尝试关机。它不保护无效 SP、压栈失败、硬件双异常或多核情况；当前没有独立异常栈、用户栈切换、SMP 支持或异常返回指令。Rust panic 仍走独立的 panic_handler，并不冒充硬件异常。

验证使用真实非法指令和 breakpoint，分别覆盖两架构 release/debug。探针在触发指令前写入临时/参数寄存器哨兵，并将原始 SP 复制到另一个 GPR。宿主脚本根据本次构建 ELF 中的触发点符号核对 PC，再校验异常码、全部 GPR 输出、哨兵、原 SP、栈对齐/范围及来源权限态。内核处理器不识别探针名称、地址或哨兵，不为测试走特殊处理路径。

本异常阶段尚未测试访存故障地址的实际路径；第四阶段加入真实缺页与权限验证。未启用定时器/外部中断，也没有普通陷入返回路径，不能宣称已有用户态 syscall 或可抢占调度；LA refill 的 ertn 在第四阶段单独实现。

## 第三阶段：启动内存与物理页

已实现 RV OpenSBI DTB 与 LA QEMU EFI 表到 DTB/initrd 的平台适配，生成 RAM、保留区和整页可用区间；在排除的 RAM 中放置位图元数据，提供物理帧分配与回收。设计、安全约束、边界和测试方法见 [内存设计](design/memory.md)。

物理分配器在开启分页前初始化，返回的帧不保证零内容，释放接口要求调用者保证所有权且没有拥有型映射/引用/DMA 使用；永久 RAM 恒等视图本身不拥有帧。页表集成见下一阶段，不将物理帧分配误称为完整虚拟内存管理。

## 第四阶段：内核分页

两架构已开启真实分页：共享地址检查与映射算法分别编码 Sv39 和 LA48 原生页项，架构层负责 satp 或 PGDL/PGDH/TLBRENTRY、失效与 MMIO 属性。RAM 暂采用恒等映射，text RX、rodata R/NX，其余普通 RAM RW/NX，零页和栈 guard 不映射。LA 关闭 DMW，由独立软件重填实际服务访存；当前仍要求恒等地址的有效内核栈。

低/高虚拟别名、重新映射、解除映射、TLB 刷新与数据帧回收已实测。真实缺页和写保护通过双架构检查；RV NX 异常通过，LA NX 被固定 QEMU 的递归异常问题阻断，明确记 XFAIL，未声称该报告路径通过。

对象所有权、空中间表保留、OOM 边界、双架构格式、验证方法和模拟器问题见 [分页设计](design/paging.md)。当前没有内核堆、高地址内核运行、用户地址空间、正常异常返回或完整地址空间回收。

## 第五阶段：帧所有权与最小堆

连续物理页请求在独立 RAM 区间内先检查后标记，失败不部分占用；FramePool 以短时内部借用提供多个不可复制的 OwnedFrames，Drop 回收，提前错误返回也能释放已完成的分配。临时硬件映射须先解除并刷新，再释放句柄；当前长期内核表页显式保留，不将普通句柄误当作自动处理 TLB 的映射对象。

分页后保留连续 512 帧作为固定 2 MiB 堆。按地址排序的空闲链表满足 Layout 对齐、拆分与双向合并，接入 GlobalAlloc 与 alloc crate；Box/Vec、对齐分配、零初始化、可失败不足和不可失败 OOM handler 均有实际检查。外层锁内不分配或格式化，当前仍限制单核/关闭中断，没有自动扩容与 IRQ-safe/SMP 设计。

完整不变量、资源所有权、unsafe 依据、代码入口与高地址迁移前置条件见 [帧所有权与堆设计](design/heap.md)。本阶段不包含高地址内核迁移、用户程序或普通异常返回。

## 第六阶段：受限 RV 用户态

RV 在有限低地址窗口建立独立用户页表，持有用户数据/表帧所有权，保留 U=0 的内核恒等映射。用户 ecall 经 write/exit 子集处理，未知调用返回错误；其他用户异常返回可信内核续点，先恢复内核 root/失效，再回收资源。S/U 陷入栈分流、嵌套帧区间、用户指针访问与单核 unsafe 借用前置见 [用户态设计](design/user-mode.md)。LA 仍没有用户态。

最终未提交源码快照 `8f4f4afa…` 的服务器 check、完整标准 46/2 回归和新增用户/嵌套探针由指挥方交叉审查后接受。受限单程序机制不等于 ELF、调度、浮点或 Linux ABI 已兼容；还未执行官方 basic。实现、失败修正与证据见阶段记录。

## 第七阶段：静态 ELF/initrd 与官方 write

纯验证器先检查有界静态 RV ELF，真实装载按 PT_LOAD 分配/清零/复制，显式策略可允许用户 RWE而内核保持 W^X。初始四 word 栈块及字符串写后读回，空间退出回收；共享页段、ET_DYN/解释器和完整 auxv 仍拒绝或不支持。接口、源码、安全前置与取舍见 [ELF 设计](design/elf.md)。

`run.YAr1ptH0` 的 dirty 源码快照 `230534ee…` 在同一服务器任务完成 55 项宿主测试、双架构检查/构建、官方适配 C write 真实运行与原 checker 2/2、完整原 46/2 和新探针。初步目标仅达到这一个官方源用例的可复现执行，不代表整组 basic、默认 PIE 产物、磁盘/execve 或平台得分；下一步所需机制见路线图，未擅自提交。

## 第八阶段：身份与系统信息

有界TaskTable提供实际身份分配/发布/getpid与退出清理；没有init/reaper时直接孤儿parent=None，父链无环，不把任意最小PID当Linux init。uname按六个65字节字段序列化，版本来自实际Cargo，整段用户写验证后复制。模块/前置/限制见task.md与syscall.md；没有fork/wait、LA用户态或完整进程语义。

run.yJZ5GzQC/run.zbGRSf65同dirty快照ba780e31…，76项宿主、标准46/2与新探针及RV write/getpid/uname原checker通过。原集合计数纠正为32，当前3/32仅阶段进展，总目标继续，不因时间/轮次或少量用例通过结束。

## 第九阶段：用户堆与时钟

有界brk的映射/回滚/TLB后释放已通过定向修订，见design/brk.md。gettimeofday使用DTB真实时基和RV time CSR；nanosleep验证有符号请求与溢出并轮询真实截止。当前无调度器，轮询占用CPU，无RTC校时/信号/LA用户态；设计理由、替代机制与边界见design/time.md。

最终run.nCsKV6FU/run.OA1J1wbu同dirty归档8d758ea6…：88项宿主、六例RV原checker、46通过/2 LA NX XFAIL及新用户/nested回归。当前RV6/32、LA0/32，磁盘/文件系统仍未实现；总目标继续，未暂存或提交。

## 2026-11-24 定位向量 IO

定位向量IO见[设计](design/positioned-vector-io.md)：raw69/70、读取先snapshot iovec防输出覆盖表，写复用冻结表/既有有界writev，显式位置不改共享游标。无readv/v2/RWF、无新增unsafe或LA用户执行。

## 2026-11-24 LA FCC复审补正

复审发现Stage3缺独立FCC0..7，已补[条件码上下文设计](design/la64-fcc.md)。本地反证/修复及原FP回归通过，服务器因自动审批拒绝尚待验收，不能沿旧六run宣称新改动通过。

## 2026-11-24 LA64 原盘基线

LA 原盘启动使用独立 boot-plan-la.conf，通过可选只读绑定暴露原版 /lib64 解释器。机制、输入和边界见[设计](design/la64-release-basic.md)。

## 2026-11-24 ELF 解释器分段读取

[ELF 解释器分段读取](design/elf-interpreter-reads.md)把原整文件缓冲换为有界元数据和逐页 PT_LOAD，主映像、总页数和堆预算保持原值。

## 2026-11-24 FAT32 挂载

[只读 FAT32 挂载](design/vfat-mount.md)支持真实主分区，和 boot 生命周期内的一处目录覆盖。卷节点按引用防止忙时卸载，分区与 FAT 链都先检查范围。

## 2026-11-24 LA64 LTP 核心三项

[LA64 LTP 启动](design/la64-ltp-startup.md)增加独立 4–5 GiB 用户窗口，保留 kernel gap，按架构解码 clone child_tid。映射与失败回收沿原地址空间策略。

## 2026-11-24 LA64 启动页预算

[LA64 启动页预算](design/la64-startup-pages.md)以主 ELF、解释器、用户栈合计判定。LA64 上限 288，RV 256。定向和原 ELF 回归核对 fork 帧开销及回收。

## 2026-11-24 LA 单次 ITIMER_REAL

[LA64 单次 ITIMER_REAL](design/la64-itimer.md)把任务截止值与 supervisor 预算分开，现有硬件 owner 选择较早者。默认 SIGALRM、pending、忽略、fork 非继承及当前信号帧边界已记录。

## 2026-11-24 msync

[RAM 共享映射 msync](design/msync.md)验证整个页区间。已共享的 canonical bytes 保持有效，私有写入不回写。

## 2026-11-24 wait4 资源统计

[wait4 资源统计](design/wait4-rusage.md)记录子及已等待子树的真实 CPU 时间和驻留页峰值，回收后先写状态再写 rusage。

## 2026-11-25 PID stat

[PID stat 设计](design/proc-pid-stat.md)从真实调度槽刷新 R/S/Z 和实际身份，导出 Linux stat 的前六字段。PID 回收和复用以 incarnation 约束。

## 2026-11-25 clock_nanosleep

[时钟休眠设计](design/clock-sleep.md)记录 115 号调用的双架构 ABI、相对与绝对截止、调度及退出回收。睡眠中的任务仍通过 PID stat 可观察。

[CPU 信息和时钟分辨率设计](design/clock-probe-environment.md)介绍原 LTP 时钟采样所需的只读 CPU 视图和 114 号查询。

## 2026-11-25 默认终止信号

[进程族默认 SIGINT / SIGTERM](design/default-termination-signals.md)复用实际 pending、mask 和停止回收机制。已登记的捕获动作仍需要架构信号帧。

[捕获 SIGINT](design/caught-sigint.md)在双架构用户栈构造各自的 UAPI 帧，使用独立的 RX 返回页，恢复前校验 PC/SP、标量 FP 和活动帧归属。clock_nanosleep 的信号中断使用实际计数器余量。

[零描述符 ppoll](design/empty-ppoll.md)为 libc pause 提供真正的等待，并复用已有计时与信号帧处理可选截止和临时掩码。

[管道 ppoll](design/pipe-ppoll.md)将真实缓冲、端点寿命和 FD 状态接入同一等待，完成时只回写 revents。

[原生 pselect6](design/pipe-pselect.md)复用 readiness，处理三个 FD 集合、EBADF、临时掩码及相对超时。原 `pselect01`/`02`/`03` 验证与 `proc-stat.c` 双架构越界忽略、128 位 `EBADF`、负/越界 `timespec` 及只读 `fd_set` 原子 `EFAULT` 探针沿用同一设计，未改动内核。

[管道容量与可读字节探测](design/pipe-io.md)在双架构共用匿名管道环与文件分发上接入 `fcntl(F_GETPIPE_SZ=1032)`（非管道返 `-EBADF`，`F_SETPIPE_SZ` 保留 `-EOPNOTSUPP`）和 `ioctl(FIONREAD=0x541B)`（读/写两端均可，坏/只读指针返 `-EFAULT`，非管道返 `-ENOTTY`），并为探索性运行脚本补充 `EXIT` 临时目录回收。

[跨进程 futex 等待唤醒与捕获 SIGPIPE 信号帧](design/futex-sigpipe.md)在双架构共用任务/信号/进程引擎中新增 `futex(98)`（`WAIT`/`WAKE`/`WAIT_BITSET`/`WAKE_BITSET` 及 `PRIVATE`/`CLOCK_REALTIME`、精确物理字节共享键与 FIFO 唤醒/`EINTR`）并将捕获信号帧投递扩展至 `[SIGINT, SIGPIPE]`，恢复断管 `-EPIPE` 与 `rt_sigreturn` 掩码，保留 `pipe13` 第 4 轮 `100` 并发子进程在既有 `2 MiB` 堆 / `64` 槽位下的 `-ENOMEM` 容量边界。
