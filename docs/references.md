# 参考来源

2026-12-30 [Phase 54](stages/2026-12-30-phase54-local-irq.md)。沿用 Phase 53 的 SBI、QEMU 10.0.2 与架构寄存器依据。另对照 [SBI TIME](https://github.com/riscv-non-isa/riscv-sbi-doc/blob/master/src/ext-time.adoc) 和仓库已有 watchdog 的定时器协议。LA 核间中断以 [QEMU CORE_SET_OFF 与 CORE_EN_OFF](https://github.com/qemu/qemu/blob/v10.0.2/hw/intc/loongson_ipi_common.c) 核对。未复制外部实现。

2026-12-30 [Phase 53](stages/2026-12-30-phase53-secondary.md)。RV64 依据 [SBI HSM](https://github.com/riscv-non-isa/riscv-sbi-doc/blob/master/src/ext-hsm.adoc) 和 [IPI](https://github.com/riscv-non-isa/riscv-sbi-doc/blob/master/src/ext-ipi.adoc)。LA64 依据 QEMU v10.0.2 的 [ROM 引导](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/boot.c)、[IOCSR 与 IPI](https://github.com/qemu/qemu/blob/v10.0.2/hw/intc/loongson_ipi_common.c) 和 [virt 设备](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/virt.c)，CPUID 位宽对照 [Linux v6.14 头文件](https://github.com/torvalds/linux/blob/v6.14/arch/loongarch/include/asm/loongarch.h)。仅核对协议和寄存器定义，独立编写实现，未移植源码。

2026-12-29 [Phase 52](stages/2026-12-29-phase52-dispatch.md)。本轮基于仓库现有调度、管道与测试实现。使用原有 QEMU 及公开判分工具复算，未引入第三方实现。

2026-12-29 [Phase 51](stages/2026-12-29-phase51-vm-pipe.md)。沿用 Phase 50 的 Yukix 性能分项对照和公开判分器。本阶段基于本仓库的页表、写时复制与等待者交接实现，未移植第三方源码。

2026-12-28 [Phase 50](stages/2026-12-28-phase50-ramfs-paths.md)。对照 [Yukix d0dcb89](https://gitlab.eduxiji.net/T2026181239913629/oskernel2026-t2026181239913629/-/tree/d0dcb89d41ee35e6e9175c1f72920cb2302d2efd) 的 RAMFS、trap.S、管道、网络及匿名页设计。未复制对方代码。

2026-12-28 [Phase 49](stages/2026-12-28-phase49-ramfs-anon.md)。参考 [Yukix](https://gitlab.eduxiji.net/T2026181239913629/oskernel2026-t2026181239913629) d0dcb89 同盘分项差距确定方向。沿用本项目实现与 Phase 48 测试环境，未移植对方源码。

2026-12-27 [Phase 47](stages/2026-12-27-phase47-total.md)。沿用 Phase 40 和 45 的公开 judge、官方盘及 OuroOS ad2c1f0 比较。复查其 kernel/src/task/user_task.rs、fs/tmpfs.rs 和 mm/address_space.rs 的目录删除与缺页路径，仅作方向参考。本轮实现未移植对方源码。脚本从外部可信目录调用判分器。

2026-12-27 [Phase 46](stages/2026-12-27-phase46-ramfs-fault.md)。沿用 Phase 45 比较提出的目录和缺页方向。实现基于本仓库 RAMFS、用户地址空间及页表接口，未引入对照内核源码。测量沿用 Phase 40 盘和公开判分脚本。

2026-12-27 [Phase 45](stages/2026-12-27-phase45-ouroos-perf.md)。参考 [OuroOS ad2c1f0](https://gitlab.eduxiji.net/T2026104869912751/ouroos/-/tree/ad2c1f081f89111bf74be628fed3aebc5cfb020d) 的编译策略、物理页准备、临时文件删除和用户态启动环境。对照程序单独构建，未移入其实现。

2026-12-27 [Phase 44](stages/2026-12-27-phase44-exec-stack-ramfs.md)。沿用项目匿名页分段清零逻辑、la64-itimer.c 系统调用约定、原盘及随赛下发的 judge 脚本。未引入第三方实现。

2026-12-27 [Phase 43](stages/2026-12-27-phase43-scheduling-environment.md)。对照 glibc 官方手册 [Memory Allocation Tunables](https://sourceware.org/glibc/manual/latest/html_node/Memory-Allocation-Tunables.html) 和 [POSIX Thread Tunables](https://sourceware.org/glibc/manual/latest/html_node/POSIX-Thread-Tunables.html)。仅用于隔离实验选参，未引入第三方实现。

2026-12-27 [Phase 42](stages/2026-12-27-phase42-hwcap-layout.md)。核对 Linux UAPI 的 [RV64](https://github.com/torvalds/linux/blob/master/arch/riscv/include/uapi/asm/hwcap.h) 与 [LA64](https://github.com/torvalds/linux/blob/master/arch/loongarch/include/uapi/asm/hwcap.h) 能力位，分析下发 ELF，未引入第三方实现。

2026-12-27 [Phase 41](stages/2026-12-27-phase41-score-budget.md)。参考官方容器 QEMU 10.0.2 的 qemu-plugin.h、公开判分器 oscomp/autotest-for-oskernel@d1bb3a3c 及下发测试盘静态 ELF。仅在隔离副本中使用分析插件，未移植第三方代码至内核。

2026-12-27 [Phase 40](stages/2026-12-26-phase40-timer-and-prefault.md)。对照区域赛下发《操作系统设计赛内核实现赛道评审准则进一步说明》第五、七部分与用户转述的群发通知。技术调研阅读 [Baozi 公开快照](https://gitlab.eduxiji.net/T2026104889912901/oskernel2026-baozi/-/tree/7674039c66806b643c6ca787577b236978eab462) 的循环分析与零页处理，用于风险比较和备选思路，未复制或移植源码。分段清零基于本项目已有 FramePool 与 zero_identity。离线计分使用 [oscomp 判分脚本](https://github.com/oscomp/autotest-for-oskernel/tree/d1bb3a3c4b27274e196a2648518525c1a304e339/kernel/judge)，不嵌入内核。

2026-12-26（Phase 26–39 规范核对汇总）：在完成 Phase 26–39 双架构性能与机制演进过程中，仅对照以下公开体系结构手册、运行时接口文档与经典算法定义以核对寄存器位域、指令编码、环境变量与 UAPI 边界，全部内核实现（含 `kernel/src/loop_offload.rs`、`kernel/src/la_sched_compat.rs`、`kernel/src/mm/{user_store,ext4_cache}.rs` 与双架构 `trap.S`/`paging.S`/`phys.rs`）均为独立编写的 Rust/汇编代码，未复制任何 Linux GPL 或其他竞赛队伍源码，`vendor/` 依赖闭包保持零修改：
- **RISC-V ISA 规范**：*RISC-V Instruction Set Manual, Volume I/II*（`Zicboz` `cbo.zero` 缓存块清零、`Zbb` `orc.b` 位操作扩展与 `Sstc` `CSR 0x14d` `stimecmp` 定时器扩展，经 DTB 全核一致性解析与运行时自检启用，无扩展时标量/SBI 回退）。
- **LoongArch ISA 规范**：*LoongArch Reference Manual, Volume 1*（`CPUCFG` 扩展位、`CSR.EUEN` `SXE`/`ASXE` 隔离、`LASX` 256 位向量指令集、`PWCL`/`PWCH` 页表遍历控制与 `lddir`/`ldpte` 软件 STLB 重填指令，以及 LoongArch ELF `R_LARCH_64` 重定位编码）。
- **用户态 ABI 与经典算法**：glibc `GLIBC_TUNABLES` 官方环境变量文档（`arena_max`/`tcache_count`/`mxfast`/`pthread.stack_cache_size`）、Linux v6.12 UAPI / man-pages（`execveat`/`open_by_handle_at`/`xattr`/`S_ISVTX`/`epoll_ctl`/`SCHED_FIFO` 等）及经典 Boyer-Moore-Horspool（1980）子串查找算法；所有解码器均对照未修改只读官方盘 `pre-20250615` 的真实指令编码并配独立宿主单元测试验证。

2026-12-14 [Phase 25 lmbench](stages/2026-12-14-phase25-lmbench.md) 依据仓库内的 Phase 24 原始运行记录、已固定官方盘中的 lmbench_testcode.sh、用户提供的成绩截图和本次同机测量。未引用或移植外部实现。

2026-12-14 [本次对照](stages/2026-12-14-phase19-24.md)采用用户提供的六张榜首截图、区域赛下发技术方案及评审准则第七节、[赛事页面](https://course.educg.net/pages/contest/contest.jsp?contestCID=0&contestID=z0ZUSt-KKQQ&my=false&tabDocID=9365475)和本项目已固定的 pre-20250615 原盘。未引入第三方源码。

2026-11-28 Phase 3t。核对 Linux `proc(5)` 中 `/proc/self/exe` 与 `/proc/<pid>/exe` 魔法符号链接及 `execve(2)` `ENOEXEC` 规范，实际 BusyBox 回退调用链由本地双架构只读原盘追踪独立确认，实现复用项目既有 `process.exec_path` 与 `Files::canonical`。[阶段记录](stages/2026-11-28-phase3t-proc-self-exe-execve.md)

2026-11-28 Phase 3s。核对 glibc NPTL 内部取消信号定义（`SIGCANCEL = __SIGRTMIN = 32`），实际失败现象、原盘 `/glibc/lib` 缺 `libgcc_s.so.1` 及修复后结果均通过只读原盘与串口独立确认，实现复用项目既有的线程定向实时信号队列与信号帧路径。[阶段记录](stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)

2026-11-28 Phase 3r。核对 Linux UAPI `<linux/mman.h>` 的 `MREMAP_MAYMOVE`（`1`）、`MREMAP_FIXED`（`2`）、`MREMAP_DONTUNMAP`（`4`）及 `mremap(2)` 语义，实际调用参数由原盘 `sscanf_long` 串口独立确认，实现复用项目既有 `UserAddressSpace` 页表与帧所有权机制。[阶段记录](stages/2026-11-28-phase3r-mremap.md)

2026-11-28 Phase 3q。通过本机 Linux UAPI `/usr/include/asm-generic/unistd.h` 确认 216 为 `mremap`，用 pre-20250615 原盘脚本、原 ELF 及真实串口核对 libctest 用例清单和结果。[阶段记录](stages/2026-11-28-phase3q-libctest-suite.md)

2026-11-27 Phase 3f。用本机 Linux UAPI `/usr/include/asm-generic/unistd.h` 核对 LP64 `__NR3264_sendfile = 71`，用 WSL Linux `os.sendfile` 复核显式和隐式输入偏移、EOF 与 `O_APPEND` 的 `EINVAL`。原盘脚本与读带宽行为由只读 ext4 提取及 ELF 反汇编确认，记录在 `logs/phase3f-linux-abi.log` 和 `logs/phase3f-rv-musl-bw-file-read.disassembly.log`。传输实现复用本项目 VFS 和流端点接口。

2026-11-27，核对 libc-test 的 IPv4 socket 用例镜像，实际前置条件和结果用原盘串口复核。实现复用项目自己的 FD 和调度机制。[libc-test socket.c](https://github.com/AssemblyScript/libc-test/blob/master/src/functional/socket.c)

2026-11-27，核对 Linux v6.12 membarrier UAPI、私有注册检查和 exec 清除，以及 musl v1.2.5 发布 DTV 时的私有屏障与信号回退。内核实现沿用项目单核调度，实际原盘调用见本轮串口。[Linux UAPI](https://github.com/gregkh/linux/blob/v6.12/include/uapi/linux/membarrier.h) · [Linux 实现](https://github.com/gregkh/linux/blob/v6.12/kernel/sched/membarrier.c) · [musl dynlink](https://git.musl-libc.org/cgit/musl/tree/ldso/dynlink.c?h=v1.2.5) · [musl membarrier](https://git.musl-libc.org/cgit/musl/tree/src/linux/membarrier.c?h=v1.2.5)

2026-11-26，核对 musl v1.2.5 用户态取消处理、阻塞调用的 `EINTR` 路径和 `shm_open` 的取消禁用。实际信号号与原盘调用由本地串口和只读提取验证。[pthread_cancel.c](https://git.musl-libc.org/cgit/musl/tree/src/thread/pthread_cancel.c?h=v1.2.5) · [shm_open.c](https://git.musl-libc.org/cgit/musl/tree/src/mman/shm_open.c?h=v1.2.5) · [libc-test pthread_cancel-points.c](https://repo.or.cz/libc-test.git/blob/HEAD:/src/functional/pthread_cancel-points.c)

2026-11-26，核对 Linux v6.12 memory devices 的字符设备号、读写和 seek，以及 libc-test 的设备访问前置条件。实现、地址校验、文件命名空间和测试夹具沿用项目自己的 ABI 路径。[Linux drivers/char/mem.c](https://github.com/gregkh/linux/blob/v6.12/drivers/char/mem.c) · [libc-test syscall-sign-extend.c](https://repo.or.cz/libc-test.git/blob/HEAD:/src/regression/syscall-sign-extend.c)

2026-11-26，核对 Linux v6.12 对普通 futex 重排的计数、同键与两把键的处理，以及私有映射和共享页的键域。项目使用自己的单核 FIFO、映像代数及共享页租约。[Linux requeue.c](https://github.com/gregkh/linux/blob/v6.12/kernel/futex/requeue.c) · [Linux core.c](https://github.com/gregkh/linux/blob/v6.12/kernel/futex/core.c)

2026-11-26，核对 Linux v6.12 futex 的相对/绝对超时转换与 realtime flag，以及 musl v1.2.5 条件变量的重排路径。原盘对操作 131/3 的实际调用从本项目串口独立确认。[Linux futex/syscalls.c](https://github.com/gregkh/linux/blob/v6.12/kernel/futex/syscalls.c) · [musl pthread_cond_timedwait.c](https://git.musl-libc.org/cgit/musl/tree/src/thread/pthread_cond_timedwait.c?h=v1.2.5) · [libc-test pthread_cond.c](https://repo.or.cz/libc-test.git/blob/HEAD:/src/functional/pthread_cond.c)

2026-11-26，核对 Linux v6.12 的同步信号等待、子退出通知、siginfo 写回次序和 LP64 ABI 字段。代码复用本项目的信号位集、调度与资源回收。[Linux signal.c](https://github.com/torvalds/linux/blob/v6.12/kernel/signal.c) · [asm-generic siginfo.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/siginfo.h)

2026-11-26 RTC、日志和 applet 查找资料。只核对设备地址、寄存器位域、用户 ABI 和 BusyBox 路径策略，Gensokyo 访问和回收代码为独立实现。

- QEMU `v10.0.2` 的 RV64 virt Goldfish RTC 地址、DTB 与低位读取锁存高位契约。[virt 地址表](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/virt.c) [RTC 模型](https://github.com/qemu/qemu/blob/v10.0.2/hw/rtc/goldfish_rtc.c)
- QEMU `v10.0.2` 的 LA64 virt RTC MMIO 布局与时间寄存器，Linux `v6.12` 对 LS7A 相同控制位和日历字段的读取约定。[LS7A 地址表](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/pci-host/ls7a.h) [RTC 模型](https://github.com/qemu/qemu/blob/v10.0.2/hw/rtc/ls7a_rtc.c) [Linux RTC 驱动](https://github.com/torvalds/linux/blob/v6.12/drivers/rtc/rtc-loongson.c)
- Linux `v6.12` 的 `RTC_RD_TIME`、`SYSLOG_ACTION_READ_ALL` 和 `SYSLOG_ACTION_SIZE_BUFFER`，以及 BusyBox `1_36_1` `which` 的 PATH 回退。实际原盘行为单独从串口核对。[RTC UAPI](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/rtc.h) [syslog 常量](https://github.com/torvalds/linux/blob/v6.12/include/linux/syslog.h) [BusyBox which](https://github.com/mirror/busybox/blob/1_36_1/debianutils/which.c)

2026-11-26，比赛入口依据用户提供的本届区域赛技术方案和首轮实测，LTP 输出格式以两张固定发布盘内脚本为准。ext4 索引结构按项目已有只读机制扩展。来源 [发布资产](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615) · [Linux v6.12 directory.rst](https://github.com/torvalds/linux/blob/v6.12/Documentation/filesystems/ext4/directory.rst) · [ifork.rst](https://github.com/torvalds/linux/blob/v6.12/Documentation/filesystems/ext4/ifork.rst)。[验收](stages/2026-11-26-dual-candidate.md)

2026-11-26，核对 clone_args 布局、版本、校验与 libc 回退。实现沿用本项目私有 mm fork。来源为 [Linux v6.12 fork.c](https://github.com/torvalds/linux/blob/v6.12/kernel/fork.c)、[sched.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/sched.h)、[glibc 2.39 clone-internal.c](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/clone-internal.c;hb=glibc-2.39) 和 [LTP 20240524 clone3](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/clone3)。[阶段](stages/2026-11-26-clone3.md)

2026-11-26，核对 getrusage 选择器、父子归属和原测例的时间采样。实现复用项目现有账本和 ABI 编码。来源为 [Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)、[resource.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/resource.h) 与 [LTP 20240524 getrusage](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/getrusage)。[原盘阶段](stages/2026-11-26-getrusage.md)

2026-11-25 参照 [Linux v6.12 statfs UAPI](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/statfs.h)、[fs/statfs.c](https://github.com/torvalds/linux/blob/v6.12/fs/statfs.c)、[ext4 盘上布局](https://www.kernel.org/doc/html/v6.12/filesystems/ext4/globals.html) 与 [LTP fstatfs](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/fstatfs)。按项目实际 VFS 和 RAMFS 配额独立实现。[原盘资产和观察](stages/2026-11-25-statfs.md)

2026-11-25 参照 [Linux v6.12 sync.c](https://github.com/torvalds/linux/blob/v6.12/fs/sync.c)、[shmem.c](https://github.com/torvalds/linux/blob/v6.12/mm/shmem.c)、[libfs.c](https://github.com/torvalds/linux/blob/v6.12/fs/libfs.c) 和 [LTP 20240524 fsync](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/fsync) / [fdatasync](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/fdatasync)。用于核对适用对象和前置依赖。内核代码按本项目既有 inode 及 VFS 机制独立实现。[原盘证据](stages/2026-11-25-file-sync.md)

2026-11-25 参照 [Linux v6.12 open.c](https://github.com/torvalds/linux/blob/v6.12/fs/open.c)、[预分配 flags](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/falloc.h) 及 [LTP 20240524 fallocate](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/fallocate)。独立复用项目 RAMFS 配额与 VFS 持有逻辑，未引入外部实现。实际原盘与 ELF 指纹见[阶段](stages/2026-11-25-fallocate.md)。

2026-11-25 对照 [Linux v6.12 open.c](https://github.com/torvalds/linux/blob/v6.12/fs/open.c)、[asm-generic syscall 表](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h) 与 LTP 20240524 的 [truncate](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/truncate) / [ftruncate](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/ftruncate)，核对长度优先、文件类型与样本依赖。按项目既有路径/VFS 接口独立实现。[实跑资产与结果](stages/2026-11-25-path-truncate.md)

2026-11-25 参照 [Linux v6.12 read_write.c](https://github.com/torvalds/linux/blob/v6.12/fs/read_write.c)、[asm-generic syscall 表](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h)、[glibc 2.39 preadv2](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/preadv2.c;hb=glibc-2.39)、[pwritev2](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/pwritev2.c;hb=glibc-2.39) 与 [LTP 20240524 测例](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls) 核对位置、flags、包装器回退和选例。只读比对来源，使用项目原有内核与探针实现。实际运行使用发布盘原 ELF，完整身份见[阶段](stages/2026-11-25-vector-v2.md)。

2026-11-25，FD 基线使用原 LA `pre-20250615` 盘和只读原 ELF。审阅 [LTP 20240524 dup](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/dup)、[dup2](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/dup2)、[glibc 2.39 dup2](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/dup2.c;hb=glibc-2.39) 与 [Linux v6.12 fd 表实现](https://github.com/torvalds/linux/blob/v6.12/fs/file.c)。这些来源用于了解容量、同 FD 回退和替换顺序。自有探针使用项目原 FD 夹具与裸系统调用，未引入第三方源码。[归档和原盘指纹](stages/2026-11-25-fd-dup.md)

2026-11-25 LA 原 `futex-core`（共享匿名 `MAP_SHARED | MAP_ANONYMOUS`）：对照固定容器/Linux UAPI `/usr/include/asm-generic/mman-common.h`（`MAP_SHARED = 0x01`、`MAP_PRIVATE = 0x02`、`MAP_FIXED = 0x10`、`MAP_ANONYMOUS = 0x20`、`MAP_SHARED_VALIDATE = 0x03` 与 `PROT_NONE/READ/WRITE/EXEC`）及 [mmap(2)](https://man7.org/linux/man-pages/man2/mmap.2.html) 规范（匿名共享页零初始化、忽略 `fd`、`fork` 跨进程可读可写共享及支持 `mprotect`/`msync` 对齐 `shmem_zero_setup`）；未复制 Linux GPL/shmem 或 LTP 源码，也未引入外部 crate，而是在项目自有的 `FramePool` / `OwnedFrames` / `UserAddressSpace` / `UserFrame` 架构上独立编写引用计数物理页实现。只读查验与运行资产继续沿用未修改的 `pre-20250615` 官方 LA 镜像 `run.RDUEbjw6`（`official-la.img.xz` `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`、`Restored vendor inputs: 0`）内的 `futex_wait01`/`futex_wait02`/`futex_wait_bitset01`/`futex_wake01`（`musl`/`glibc`）。

2026-11-24 LA64 Stage 3：对照 *LoongArch Reference Manual, Volume 1*（`CSR_EUEN 0x2` `FPE=1` / `SXE` / `ASXE`、`FCSR0` bits `[20:16]`/`[9:8]`/`[4:0]`、`CSR_PRMD` `PIE`、`CSR_TCFG 0x41`、`CSR_TICLR 0x44`、`CSR_ECFG` `TI` 与 `csrwr rd, csr` 写回旧值覆盖源寄存器的 ISA 语义），以及固定离线容器内 `/usr/include/linux/stat.h` 与 `/usr/include/linux/fcntl.h`（`struct statx` 256 字节布局、`STATX_BASIC_STATS=0x7ff`、`STATX__RESERVED`、`AT_EMPTY_PATH`/`AT_SYMLINK_NOFOLLOW`/`AT_NO_AUTOMOUNT`/`AT_STATX_SYNC_TYPE`）；参考仓库既有 RISC-V 浮点现场/看门狗实现与只读参考组 `tests-artifacts/official-basic/basic/user/lib/arch/loongarch64/syscall_ids.h.in`（确认 LA64 UAPI 省略 `79`/`80` 而使用 `SYS_statx=291`，以及容器内 GCC `lp64d` 启动约定；`vendor/` 与原始竞赛盘 `Restored vendor inputs: 0` 全程未改动），未新增外部 crate 或复制第三方内核源码。

2026-11-24 LA64 Stage 2：对照 *Devicetree Specification*（`pci-host-ecam-generic` 主桥 `reg`/`bus-range`/`ranges` 空间码与 `dma-coherent`）、*PCI Express Base Specification*（ECAM 偏移与 `Command=0` BAR 尺寸探测协议）、*Virtual I/O Device (VIRTIO) Version 1.2*（VirtIO-PCI 能力结构 `COMMON_CFG=1`、`NOTIFY_CFG=2`、`ISR_CFG=3`、`DEVICE_CFG=4` 及 `VIRTIO_F_VERSION_1` bit 32）与 *LoongArch Reference Manual, Volume 1*（`dbar 0` 设备序屏障及页表 `MAT=0` 强序非缓存设备属性），并结合固定离线容器内 QEMU v10.0.2 `loongarch64` `virt` 实机转储 `.dtb`（`1048576` B，`/pcie@20000000`）交互核对；继续直接复用仓库既有的只读未改动三方包 `vendor/virtio-drivers v0.7.5`（`PciRoot`、`PciTransport`、`VirtIOBlk` 抽象及既有 Apache/MIT 声明，`Restored vendor inputs: 0`，未增改 `vendor/`），未新增任何外部 crate 或复制第三方内核驱动实现。

2026-11-24 LA64 Stage 1：对照 *LoongArch Reference Manual, Volume 1: Basic Architecture*（CSR `CRMD 0x0`/`PRMD 0x1`/`EUEN 0x2`/`ECFG 0x4`/`ESTAT 0x5`/`ERA 0x6`/`BADV 0x7`/`EENTRY 0xc`/`PGDL 0x19`/`PGDH 0x1a`/`PGD 0x1b`/`SAVE0 0x30`/`TLBRENTRY 0x88`/`TLBRBADV 0x89`/`TLBRSAVE 0x8b`/`TLBRELO0 0x8c`/`TLBRELO1 0x8d`/`TLBREHI 0x8e`、异常处理、CPUCFG 字 `0x4`/`0x5` 恒定计数器参数计算公式 `CCFREQ * CCMUL / CCDIV` 及 `rdtime.d`）、`/usr/include/asm-generic/unistd.h`（LP64 syscall 号与 `$a7`/`$a0..$a5` 寄存器约定）与既有 QEMU v10.0.2 PNX 实证（保留 `loongarch64/paging-noexec` XFAIL 边界）。全部代码均基于项目既有架构与接口独立编写，未复制 Linux/GPL 源码或引入新外部 crate。

2026-11-24 `readv`：通过 `search_web` 核对 [readv(2) - Linux manual page](https://man7.org/linux/man-pages/man2/readv.2.html) 的 `IOV_MAX`、`ssize_t` 溢出、`EBADF`/`EINVAL`/`EFAULT`/`EISDIR`/`EAGAIN` 语义及零长度 `iovec` 不访问缓冲区约束；结合 Linux v6.12 `fs/read_write.c`（`do_readv` / `vfs_readv`）、`lib/iov_iter.c`（`import_iovec`）与 `fs/pipe.c`（`pipe_read`）设计机制与状态转移，独立在仓库现有 `FileRequest`、`pipe::Endpoint` 与 `UserAddressSpace` 上实现，未复制任何 GPL 代码或引入新依赖；同时检索参考 LTP `testcases/kernel/syscalls/readv/readv01.c` 与 `readv02.c` 用途以解释 `pre-20250615` 原镜像中未改动原 ELF 的串口实测输出。


2026-11-24 positioned IO：网页工具连接失败后curl取得维护者[pread/pwrite(2)](https://man7.org/linux/man-pages/man2/pread.2.html)（忽略副本SHA256 3d9740210005988936aca69df7e8e233a91317def9f9d32e0135f32bec25d493），核对显式位置/f_pos不变与Linux O_APPEND区别。直接读[Linux v6.12 fs/read_write.c](https://github.com/torvalds/linux/blob/v6.12/fs/read_write.c)（81883d53d3c5fc03f6bc96c3dc9ca85418f792f3aee698e8452c1da56753dbfc）ksys_pread64/pwrite64与rw_verify_area，确认负offset在fd lookup前、stream能力在访问模式前、signed offset+count溢出EINVAL。只参考语义，独立复用本项目read_at/write_at及原write_file，没有复制GPL代码。

读取LTP官方[20240524 pread](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/pread)与[pwrite](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/pwrite)01/02源码解释原ELF日志。四源忽略副本SHA：pread01 53b0edf876b0e4f05f5225b51fca5b90082c6f774ea6cd6ba88e00d2f065f091，pread02 fcd13461901dad93a1ef8dc440430baa178380704d984233d990b091e89ff28e，pwrite01 971bfb478c42f77405c32a932fbb693c9029cf3c68c7ee661031a2c0bb0c4f11，pwrite02 08b1a24989164b71ff3c942f3e540200dd04938d39e227846f5c1350fa4e28de。未重编/改写原测试，也不声明此tag足以逐字节重建发布ELF。


2026-11-24 提交整理 13/13（用户已明确授权commit，未授权push）：功能代码取自历史dirty归档 run.062bb344 / SHA256 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4；提交不倒填历史日期。本次实际验证：make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all；日志 logs/commit-split/validation/13.log。 AI范围：原功能实际贡献按原AI/来源/阶段文档保留；本次提取、审查、验证与提交说明由Codex完成。下文dirty/未授权/旧HEAD均是功能开发当时的历史记录，不描述本次发布状态。

2026-11-24 times/CPU记账：网页工具连接失败后curl取得维护者[times(2)](https://man7.org/linux/man-pages/man2/times.2.html)，忽略副本logs/times-man7.html SHA256 59c25c75027313a30b187caa90c1e612a60c6340a8298371181db75b0ca32153；核对tms四字段、wait过的子/孙累计、USER_HZ、任意过去的返回原点、NULL与EFAULT。直接读已存[Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)的do_sys_times/SYSCALL_DEFINE1(times)（源码SHA e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69），确认自身/子时间分别换算、可NULL、copy_to_user错误不阻止未来查询；不复制Linux实现。采样/账本独立使用本项目已有Frame/Task/Clock/事件机制，无新依赖。原basic源/checker来源沿固定pre-20250615，自己的times.c另列，不替代官方ELF。


2026-11-23 execve：网页工具连接失败后curl读取维护者[execve(2)](https://man7.org/linux/man-pages/man2/execve.2.html)，忽略副本logs/execve-man7.html SHA256 ea744b044227c50f852b8cd6165b5e48ed5c8afecf2258710b5e74b06defd309；核对映像替换、PID保留、FD_CLOEXEC、caught/ignored disposition与FP默认环境。对Linux v6.12 fs/exec.c额外获取返回HTTP429，未作为已读源码或实现依据。实际机制独立复用本仓库ELF/用户页/FD/signal/thread模块，未移植Linux源码、未新增依赖。原basic execve/test_echo源与checker沿用固定pre-20250615来源；自有exec.c及PT_INTERP失败合成夹具明确另列，不冒充官方ELF。


2026-11-23 NOFILE：网页工具失败后curl读取维护者[getrlimit(2)](https://man7.org/linux/man-pages/man2/getrlimit.2.html)（忽略副本SHA23a6b91999ed770f7260aeb763199512080d2b6daf55ebf42e3fb02635b14376），直接检查已保存[Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)（e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69）的new copyin/目标解析/do_prlimit更新/old copyout顺序。取得[file.c](https://github.com/torvalds/linux/blob/v6.12/fs/file.c)（b7941baea1a17ce6bedc84fdf7096ecf4963ff0ee65929ed620a6b56401be99b）和[fcntl.c](https://github.com/torvalds/linux/blob/v6.12/fs/fcntl.c)（01474318202dfc2c099d43ae8d41be6037aaf9d26a35f4016e343e146fc5d144）核对FD数字边界、minimum类型/errno与原FD先解析；WSL asm-generic/unistd.h核对163/164/261。仅参考行为，独立在原Task/FD实现，不复制GPL实现或引入依赖。


2026-11-23 getrandom：网页工具连接失败后直接curl取得维护者[getrandom(2)](https://man7.org/linux/man-pages/man2/getrandom.2.html)（忽略副本SHA366f0e7e27c7bd5e361e782bb12ce23215dabcd20ddc505eb91451cda49f7b3d）与[Linux v6.12 random.c](https://github.com/torvalds/linux/blob/v6.12/drivers/char/random.c)（395bb854da12bb40d491dbc129063218b3f45f65bacaa8e21b17a4584bea4d3c），核对flag组合、ready先于import、zero/read与256B约定。只参考行为，未复制GPL代码。读取LTP官方20240524 tag的getrandom01–05原源用于解释原ELF日志；不改case、不声称tag源码与发布ELF逐字节可重建。QEMU v10.0.2 [virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/virt.c)（dfb85521e8186e85d0f7995ed51779a1c9809eee7ef4b644d43d965db6842db1）与[boot.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/boot.c)（ba00203e22a00f4ba6b0a86804b8a622109516c3901198218db6aeb64ff56393）用于核对自定义DTB装载/seed重置路径；自写sanitizer只用于有界probe，未复制QEMU算法入内核。


2026-11-23 ELF 生命周期阶段（Antigravity）：本阶段基于仓库既有内核源码（`user_elf.rs`、`disk_elf.rs`、`mm/heap.rs`、`mm/user.rs`、`mm/paging.rs`、`process.rs`）与实证串口日志推进，未新增第三方依赖或外部源码摘抄；原测例资产沿用既定 `pre-20250615`（`4b40ee92e8b594fb20e3957ebc2f79ad43aca538`）及现有测试脚本。

2026-11-23进程组：网页工具连接失败后用curl直接读取[setpgid(2)](https://man7.org/linux/man-pages/man2/setpgid.2.html)、[setsid(2)](https://man7.org/linux/man-pages/man2/setsid.2.html)及[Linux v6.12 kernel/sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)。忽略副本SHA256依次69a6535022713b483ff702de41ac99ed85203329cc291c708064004ecea94be6、52cbc1904742df69556104f71d3279f93581756579881c85cee8e37be37c7f30、e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69。另核对既有WSL /usr/include/asm-generic/unistd.h的kill129及setpgid/getpgid/getsid/setsid154–157。核对session/直接子/首领与错误顺序；独立在既有有界TaskTable实现，未复制Linux源码或引入GPL依赖。另直接读取[kernel sysctl文档](https://www.kernel.org/doc/html/latest/admin-guide/sysctl/kernel.html#pid-max)，忽略副本SHA19818c851fa066d05dd8df10875ddd8c0c176b0536540ffb5c3245516c629c71，确认pid_max为exclusive上界，文本来自本项目inclusive MAX_PROCESS_ID+1。


2026-11-23 共享 VM：直接取得维护者 [mmap(2)](https://man7.org/linux/man-pages/man2/mmap.2.html)，忽略副本 logs/mmap-man7-shared.html 的 SHA256 为86675e35754bc15ac0f392afa4a9fe806b7cfa0770b4df2d04092a084b7774df。核对跨映射/文件可见性、关闭 fd、O_RDWR 权限、尾页与整页 EOF/SIGBUS。网页工具连接失败后用 curl 取得全文。未复制文档或 Linux 实现；本项目 Codex 独立编写 canonical page/lease 集成，既有 RAMFS 的 ArceOS 来源与许可保留。当前 EBUSY 长度锁明确非完整 Linux 截断语义。


2026-11-23接手复审：直接读取维护者文档[chown(2)](https://man7.org/linux/man-pages/man2/chown.2.html)、[sigpending(2)](https://man7.org/linux/man-pages/man2/sigpending.2.html)，原文保留忽略的logs/review-*.html，用于核对-1保留、setid位、blocked/ignored/fork pending关系。没有复制其实现代码。fcntl与文件操作是本项目有界FD池/RAM节点的增量，SIGPIPE修正基于Antigravity原SignalState，来源/作者与实际审查贡献分开。捕获handler、非root凭据转换、完整信号与DAC语义未冒称实现。

- **动态链接、`signal`/`clone`/`prlimit64`/`clock` ABI 核对（2026-11-23 `abi-compat` 阶段）**：
  - WSL Linux UAPI 头文件 `/usr/include/asm-generic/unistd.h`（核对 `134 = __NR_rt_sigaction`、`135 = __NR_rt_sigprocmask`、`123 = __NR_sched_getaffinity`、`29 = __NR_ioctl`、`113 = __NR_clock_gettime`、`261 = __NR_prlimit64`、`220 = __NR_clone`、`176 = __NR_getgid`、`54 = __NR_fchownat`、`25 = __NR_fcntl`、`278 = __NR_getrandom`）、`/usr/include/asm-generic/signal.h` / `signal-defs.h`（`SIG_BLOCK`/`SIG_UNBLOCK`/`SIG_SETMASK`、`SIGKILL`/`SIGSTOP`/`SIGPIPE`）、`linux/sched.h`（`CLONE_PARENT_SETTID`/`CLONE_CHILD_CLEARTID`/`CLONE_CHILD_SETTID`/`CSIGNAL`）与 `linux/fcntl.h`（`AT_EMPTY_PATH=0x1000`）。本阶段由项目代码在自有 `fs::procfs`、`task::signal`、`file.rs`、`process.rs` 与 `syscall.rs` 中独立实现，未复制 Linux 或 glibc 源码。
  - 本地交叉库反汇编核对：`riscv64-linux-gnu-objdump` 检查 `/usr/riscv64-linux-gnu/lib/ld-linux-riscv64-lp64d.so.1`（`0x156a8..0x156da` `fstat64` 调用 `newfstatat` `AT_EMPTY_PATH`）及官方运行时 `libc.so.6` 中 `__libc_sigaction`（`0x35b36..0x35ba6`，确认 24 字节 RV64 内核 `struct sigaction` 布局、无 `sa_restorer`）与 `_Fork@@GLIBC_2.34`（`0x92084..0x920c0`，确认 `clone` 传入 `0x0120_0011` 与 `a4=ctid`）。

- **RISC-V 浮点架构与特权级规范（2026-11-22 `fp-context` 阶段）**：
  - *The RISC-V Instruction Set Manual, Volume II: Privileged Architecture* (v1.12)：`sstatus.FS` 字段定义（bits 14:13，`00=Off`、`01=Initial`、`10=Clean`、`11=Dirty`）、`sstatus.SD` 汇总语义与 `sstatus.UXL=2`（bits 33:32，`UXL=64` 常量 `0x2_0000_0000`）。本阶段由 `kernel/src/arch/riscv64/user.rs` 与 `user.S`/`trap.S` 按项目现有 `UserContext`/`TrapFrame` 结构独立实现，未使用外部代码片段。
  - *The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA*：`F`/`D` 扩展 32 个 64 位浮点寄存器（`f0`–`f31`，`FLEN=64`、`fsd`/`fld` 保持双精度及单精度 NaN-boxing 语义）及 `fcsr`（含舍入模式 `frm` 与异常累积标志 `fflags`）。
  - GNU Binutils (`riscv64-linux-gnu-objdump -M no-aliases`)：用于验证 `fp_fork.elf` 实际包含压缩浮点栈指令 `c.fsdsp`/`c.fldsp` 并避免默认反汇编别名显示为 `fsd`/`fld`。
  - LTP 再探针与运行时错误码核对（2026-11-22 `run.364395ce`；**2026-11-23 已纠偏**）：原记录曾把 `exit01` 触发的 syscall `135` 误记为 `rt_sigaction`；已依据 `/usr/include/asm-generic/unistd.h` 纠正为 `134 = rt_sigaction`、`135 = rt_sigprocmask`（`123 = sched_getaffinity`、`29 = ioctl`）。`glibc` 动态链接器报 `libc.so.6: cannot stat shared object: Invalid argument`，最终确认对应 `newfstatat(fd, "", &st, AT_EMPTY_PATH)`。

Pipe ring/阻塞队列接口由本项目AI独立实现，没有导入Linux pipe.c实现。实际核对WSL Linux UAPI `/usr/include/linux/limits.h` 的PIPE_BUF=4096与`/usr/include/asm-generic/signal.h`的SIGPIPE=13，pipe2号59沿用已取得的Linux v6.12 asm-generic/unistd.h；远程pipe.c/limits.h请求遇429未取得，不写成已审该版本实现。初始FIFO/FD/Context所有权沿用本项目已验证接口。

早期LTP资产来自固定pre-20250615原始盘，源tag对应 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，直接读取该ref的ltp-full-20240524/VERSION=20240524、exit01源及tst_res.c；这固定比赛快照，不冒称全部ELF编译参数可由源码推定。exit01源为IBM/Cyril Hrubis等作者的GPL-2.0-or-later，getpid/getppid与库保留各自上游声明；ELF/运行库只用于忽略目录验证资产，无代码复制入内核。原始ELF SHA三次探针独立对比全部相同，解释器文件名适配与派生子集FS明确记录，见stages/2026-11-22-pipes.md。trap值的objdump解码是独立指令编码实验，不冒充完整ELF PC关联反汇编。

新增增量命名空间 `kernel/src/fs/overlay.rs` 与跨组用户探针由Codex在现有有界RamFs/Node接口上实现，没有复制Linux OverlayFS或其他内核实现；RAM文件字节行为的原ArceOS来源/许可继续适用，不能将增量层独立设计等同于全部文件系统独立原创。架构差异与未引入copy-up/whiteout边界见design/root-namespace.md。

可写syscall的号码与open标志直接核对Linux v6.12 [asm-generic/unistd.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h)（SHA256 aec51e459e2b113bcf8e16c99be09d5384fe3f4fa4a16100dfe0e71dbc0e172a）及[fcntl.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/fcntl.h)（0908276bc4c3da9314d4986bd07c19f9ce8f403f602d40a8be0599249db95515）；原文留在忽略logs目录，未复制Linux实现。可写frontend/自有用户probe与原RAMFS来源区分，有限语义见design/writable-files.md。

新增适配 `kernel/src/fs/ramfs.rs` 的文件字节行为来自下述axfs_ramfs 0.1.2 `file.rs`（Yuekai Jia，选择Apache-2.0），代码位置保留来源；新增有界分配/所有权/元数据与VFS挂载为本项目AI辅助适配，具体差异见design/bounded-ramfs.md。vendor原包保持不变，不把改写适配的结论倒记为原包具备的能力。

## 2026-11-22：官方参考家族 RAMFS 组件

已直接阅读用户给出的ref/doc/ref-info.md（2025材料），据此评估复用；不将其解释为全部本届条款已核实。[axfs_crates](https://github.com/arceos-org/axfs_crates/tree/2841e2dd7ef131cc98d465863f7b3badeb72907e) 的axfs_ramfs/vfs0.1.2、[axerrno0.1.0](https://github.com/arceos-org/axerrno/tree/fc9676b267e9dddd89d65720403e24d420928cc9)选择声明中的Apache-2.0；spin0.9.8 MIT、lock_api0.4.14和scopeguard1.2.0保留原MIT/Apache声明。直接下载static.crates.io原发布包，全部源码保持原字节；六包版本/包SHA/源commit/声明见[锁定清单](ramfs-import-manifest.json)。标准[Apache许可全文](https://www.apache.org/licenses/LICENSE-2.0.txt)另附docs/licenses，不冒称发布包本来带该文件。新Cargo目录校验清单覆盖归档全部文件、package为原归档SHA，隐藏原文件按字节备份；没有删除校验项或修改上游源码掩盖差异。设计/边界见design/ported-ramfs.md。

## 2026-11-22：线程登记 ABI

核对Linux v6.12原始源码：[futex/core.c](https://github.com/torvalds/linux/blob/v6.12/kernel/futex/core.c)（robust/owner-death/pending/2048上限，SHA256 cf4b088c8b18e5d3cc9d33d52cd38326f5ff7ca1d23a979c6a0e3b5261b8e40e）；[futex/syscalls.c](https://github.com/torvalds/linux/blob/v6.12/kernel/futex/syscalls.c)（登记/查询/长度先写，e06a96ec7d945a2afbbc2d71af0c39ca27a84030f9d1377b4f33aec3af2c36b9）；[fork.c](https://github.com/torvalds/linux/blob/v6.12/kernel/fork.c)（set_tid_address和mm_release仅mm_users>1存零，90342b5b1d7708052564b95a8855a19b3925fe0d1c3f018b472dc66045328433）。下载原文在忽略logs目录；独立Rust实现核对行为，未复制C代码，未支持共享futex或PI同步。

## 当前启动实现

本阶段由 AI 按模块边界生成最小实现，未引入或批量复制 Starry/Vegar、ArceOS 等内核源码，尚无第三方 crate 依赖。汇编指令、SBI 调用号和 MMIO 常量按平台接口使用；以下材料用于理解和核对。

- 本地 `ref/doc/内核项目初始化指南-T202510213995926.md`：参考启动、链接和早期项目演进顺序；该指南包含的实现与解释仍需独立验证。
- [QEMU v10.0.2 LoongArch boot.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/boot.c)：核对直接加载 ELF、入口和物理地址转换。
- [QEMU v10.0.2 LoongArch virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/virt.c) 与 [virt.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/loongarch/virt.h)：核对机器内存窗口、UART 和 GED 设备。
- [QEMU v10.0.2 generic_event_device.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/acpi/generic_event_device.h)：核对 S5 sleep-control 的位定义。这里只使用硬件接口常量，未复制 QEMU 设备实现。
- [RISC-V SBI specification](https://github.com/riscv-non-isa/riscv-sbi-doc)：SRST 系统复位接口。
- [Rust LoongArch bare-metal targets](https://doc.rust-lang.org/rustc/platform-support/loongarch-none.html)：hard-float / soft-float 目标的 ABI 与内核寄存器使用约束。
- [原工具链 LoongArch 目标定义](https://github.com/rust-lang/rust/blob/6067b3631/compiler/rustc_target/src/spec/targets/loongarch64_unknown_none.rs)：核对原 none 目标的 `+f,+d` 和 `lp64d`；随后在镜像内核对新工具链整数目标的实际 cfg 与 ELF ABI。
- [Linux v6.12 LoongArch CSR 定义](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/include/asm/loongarch.h)：核对 ECFG、ESTAT、ERA、BADV、PRMD、EENTRY 编号及 Ecode/ESubCode 位域；未复制 Linux 异常处理实现。
- [QEMU v10.0.2 LoongArch CPU 定义](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/cpu.h)：核对 INE、BRK 等异常码，与实际 QEMU 输出交叉验证。

指定镜像还包含 Rust、GCC、QEMU 等开发工具，使用版本见 evaluation-environment.md。这些工具不作为本队独立实现的代码贡献。

后续每次引入库或复制/改写源码时，记录具体 URL、commit、许可证、用途、修改范围，并在对应源码保留来源信息。项目代码许可证尚待开发者确定。

## 启动内存与 DTB

- [DTSpec Flattened Format](https://devicetree-specification.readthedocs.io/en/stable/flattened-format.html)：header、reservation map、结构 token、字符串与对齐规则。
- [DTSpec Device Nodes](https://devicetree-specification.readthedocs.io/en/stable/devicenodes.html)：memory 节点及地址/长度 cells。
- [QEMU v10.0.2 boot.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/loongarch/boot.h) 与上述 boot.c：EFI 系统/配置表布局、DTB/initrd GUID 和 direct-boot 参数；只使用接口定义，未复制 QEMU 实现。
- [QEMU v10.0.2 virt-fdt-build.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/virt-fdt-build.c)：核对 DTB 生成与内存节点；和 EFI initrd 来源分别处理。

区间、DTB 子集解析与位图代码由 AI 按本项目边界实现，并以合成数据及实际 QEMU 交叉验证；仍无第三方 crate 依赖。

## 分页与 TLB

- [RISC-V Privileged Architecture，Supervisor](https://docs.riscv.org/reference/isa/priv/supervisor.html)：Sv39、PTE、satp、规范地址和 SFENCE.VMA；本实现使用整数目标支持的 Sv39 基础机制，不引入可选 PBMT 扩展。
- 上述 Linux v6.12 LoongArch CSR 头文件：核对 PGDL/PGDH/PGD、STLBPS、TLBRENTRY、TLBRBADV/ERA/ELO/EHI、DMW 和 ELO 的 NX/NR/MAT 位；仅按接口编码，没有复制 Linux 页表或重填实现。
- [QEMU v10.0.2 LoongArch tlb_helper.c](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/tcg/tlb_helper.c)：核对页对填充、PS、NX/NR、缺页/修改异常的实际模拟行为。
- [QEMU v10.0.2 LoongArch cpu.c](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/cpu.c)：核对 LA464 地址位宽、异常进入与 BADI 更新。实际 NX trace 与 `loongarch_cpu_do_interrupt` 中 `cpu_ldl_code(env, env->pc)` 在进入 EENTRY 前再次触发 NX 的路径对应，记录为固定环境的已知失败。
- [Linux v6.12 LoongArch tlbex.S](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/mm/tlbex.S)：查阅其 refill 使用原生 CSR/指令的边界；本项目采用自有四级软件遍历与当前恒等栈保存，没有复制该汇编实现。

页表算法、物理表存储、重填汇编与测试由 AI 按本项目边界编写。以上为规范与实现行为核对，不将第三方系统实现归为本项目贡献，未新增第三方源码依赖或修改比赛镜像。

## 帧所有权与内核堆

- [Rust GlobalAlloc](https://doc.rust-lang.org/core/alloc/trait.GlobalAlloc.html)：核对 Layout、null、配对释放、禁止 unwind 与分配器重入约束。实际采用固定 nightly，dev/release 保持 panic=abort。
- [Rust alloc_error_handler](https://doc.rust-lang.org/unstable-book/language-features/alloc-error-handler.html)：no_std 全局分配失败处理入口；使用镜像已有目标的标准 alloc crate，没有引入第三方堆分配器。

连续页算法、FramePool/OwnedFrames、arena 空闲链表、锁适配与测试由 AI 按本项目不变量实现，没有复制第三方 allocator 源码。引用标准库 API 不等于独立实现 Box/Vec，其存储由本项目 GlobalAlloc 提供。

## 官方测例材料（外部快照，不入 Git）

- [oscomp/testsuits-for-oskernel](https://github.com/oscomp/testsuits-for-oskernel)：全国大学生操作系统比赛官方测例仓库。本地已有检出，可用 ref `origin/pre-2025` = `8b58dd16d26d30f7c74d48d5832d870d3051b703`；后续固定对象提取的外部快照用于服务器构建。该 ref 的 `basic/` 是本次材料集合，`scripts/basic/basic_testcode.sh` 为整组入口，`basic/user/src/oscomp/test_runner.py` 与各 `*_test.py` 为官方判分脚本。当前只实际执行其中write，未运行整组入口。
- 用途与范围：仅作为**外部测试材料**引用，不复制其实现代码到本项目内核。11月13日基线盘点时尚未提取/构建，后来从固定对象提取到忽略的tests-artifacts，并上传服务器快照构建和通过initrd运行；第三方源码、检查器、ELF不入本项目Git。实际过程见ELF阶段记录。
- 授权状态：仓库根目录未见 LICENSE 文件，`basic/` 的授权未在本地材料中确认；引入前需补充记录来源、版本与用途。
- 官方 basic 用户程序的 ABI 事实（`ecall` + `a7` 系统调用号、`a0..a5` 参数、入口 `0x1000`、LP64D 硬浮点、初始栈 `sp[0]=argc`）来自该 ref 的 `basic/user/lib/arch/riscv/{crt.S,user.ld,syscall_arch.h}` 与 `basic/user/lib/syscall.c`，以及基于 musl riscv64 通用系统调用号的 `basic/user/lib/arch/riscv/syscall_ids.h.in`（该文件自述基于 <https://git.musl-libc.org/cgit/musl/tree/arch/riscv64/bits/syscall.h.in>）。

## 受限 RV 用户态机制

RV 权限位、ecall、sscratch、sret 等接口沿用上文 RISC-V 特权架构来源；write/exit 号与负错误值对应已有官方测例 ABI 材料。用户地址空间、陷入栈契约、局部 syscall 派发和自写探针由 AI 按本项目现有内存机制编写，没有复制第三方内核或新增 crate。实际代码、审查修正及证据见 design/user-mode.md；该机制阶段尚未运行官方ELF，后续结果见下节。

## 静态 ELF 与官方 write 实跑

测试源固定对象为上文`8b58dd16d26d30f7c74d48d5832d870d3051b703`，提取树摘要`3f32a3eb585d26a571296d455f2b9cb45638b63e054e119141f79e3bcbdcc907`。上游CMake、CRT、链接脚本、write源码和write_test.py/test_base.py作为外部测试材料保留；执行的适配C仅通过LINK_FLAGS增加`-static -no-pie -Wl,--build-id=none`，未修改测试逻辑或检查器。产物摘要`eb510ba1fa2ec7429007d040ee20713953051de2d0adea57ee1124a0280f686b`，原A/B产物拒绝与对照也保留。授权信息仍按本地所见如实记录，未凭公开仓库推断可任意再分发。

库内字节验证器、布局计算、装载器与检查器调用适配由AI按本项目边界编写，没有复制第三方内核实现；适配器直接import未修改的官方checker，不把其判定逻辑称为本项目原创。完整当前范围、构建/源码差异、服务器日志及限制见design/elf.md与ELF阶段记录。原始测试源码/产物/日志在忽略目录和远端快照，不入Git。

## 时间与 nanosleep 的核对材料

固定官方对象的basic/user/include/stddef.h、lib/syscall.c、src/oscomp/sleep.c和sleep_test.py用于核对字段、调用号与原checker；未修改或将它们复制为内核实现。get_time单位毫秒、sleep(1)仅要求差值>=1毫秒的限制来自直接读取该源。DTB时基与RV time CSR沿用上文规范/已有FDT解析，换算、轮询与定向探针由AI按项目约束实现。没有新增crate/第三方驱动，时间来源不是主机RTC。当前实际六例与完整快照/命令见接续阶段，原始源码/ELF/日志继续排除于Git。

## 块设备候选（尚未引入）

Codex直接读既有../ax-pci/vendor/virtio-drivers：Cargo版本0.7.5、repository rcore-os/virtio-drivers、MIT LICENSE、.cargo-checksum.json的package摘要d6a39747311dabb3d37807037ed1c3c38d39f99198d091b5b79ecd5c8d82f799；此package字段不是本地整树已独立校验的承诺。Hal/mmio/queue/blk只用于设计审查，当前没有复制进内核或新增依赖。选择、修改与离线闭包将在真正引入时另记，不能把参考系统vendor整体作为项目原创。旧ref/doc/oscomp.md仅作设备布局/构建问题索引，不作为本届参数确认。

## 2026-11-15：实际引入的离线VirtIO闭包

来源为用户既有../ax-pci/vendor副本，外部包元信息指向crates.io与各包repository；本项目只复制以下闭包到vendor，不引入axdriver/ArceOS骨架/ext4库。Codex独立核对695个登记文件均匹配各自.cargo-checksum.json，package摘要与Cargo.lock一致。没有修改库源码；未重新下载发布包验证远程真实性，锁定包摘要完整保留在Cargo.lock，不在此重复抄写11条长值。

| 包 | 版本 | Cargo声明许可证 | 登记文件数 |
| --- | --- | --- | --- |
| virtio-drivers | 0.7.5 | MIT | 35 |
| bitflags | 2.11.0 | MIT OR Apache-2.0 | 60 |
| byteorder | 1.5.0 | Unlicense OR MIT | 13 |
| enumn | 0.1.14 | MIT OR Apache-2.0 | 10 |
| log | 0.4.29 | MIT OR Apache-2.0 | 22 |
| proc-macro2 | 1.0.106 | MIT OR Apache-2.0 | 32 |
| quote | 1.0.45 | MIT OR Apache-2.0 | 34 |
| syn | 2.0.117 | MIT OR Apache-2.0 | 105 |
| unicode-ident | 1.0.24 | (MIT OR Apache-2.0) AND Unicode-3.0 | 23 |
| zerocopy | 0.7.35 | BSD-2-Clause OR Apache-2.0 OR MIT | 291 |
| zerocopy-derive | 0.7.35 | BSD-2-Clause OR Apache-2.0 OR MIT | 70 |

各包许可证/版权文本随源码保留，Unicode数据附加许可也保留；不把第三方协议/宏代码写成本项目原创。引入目的为复用MMIO/PCI传输与VirtQueue/VirtIOBlk，当前feature仅编译，HAL/设备操作尚待实现。服务器实际离线结果run.rPrgr9sh及范围见block设计。

## 进程ABI核对

### 私有VM与启动随机输入（2026-11-20）

直接读取[Linux v6.12 mm/mmap.c](https://github.com/torvalds/linux/blob/v6.12/mm/mmap.c)（SHA `590721f62c718c191496173fa34cf1187c39f5043a272afd1065fb7358ab9f7d`）、[mm/mprotect.c](https://github.com/torvalds/linux/blob/v6.12/mm/mprotect.c)（SHA `f4de6380e20eda0d4f516fcc1d8ad6af2aaa52432e0131aabedc264384ada348`），核对私有fd/匿名、offset、FIXED_NOREPLACE、范围/洞/零长度等接口语义；本项目shadow页表/记录/回滚为独立Rust实现，没有复制Linux VM代码。共享/COW/懒分配等未实现不冒称。

[QEMU v10.0.2 hw/riscv/virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/virt.c)（SHA `dfb85521e8186e85d0f7995ed51779a1c9809eee7ef4b644d43d965db6842db1`）实际写32B chosen/rng-seed；[util/guest-random.c](https://github.com/qemu/qemu/blob/v10.0.2/util/guest-random.c)（SHA `4f0598bfe3d49932c7f2ec561f59831d404be7f6220b46055b0287d2ec0b9e50`）非确定性/非replay路径调用qcrypto_random_bytes，固定测试启动无-seed/replay。作为信任平台输入，不等于独立证明宿主熵质量。[RFC8439](https://www.rfc-editor.org/rfc/rfc8439)（原txt SHA `25bef70fbf7a07ff45c2fe4cb7c6ce954eac687413d8610603268b4e4415324c`）2.3block/已知向量用于自写ChaCha20流；没有第三方crate复制/新增依赖，未宣称密码学审计/完整熵池/周期reseed。

匹配原盘checker为官方tag对应commit `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`的basic/user稀疏检出，原源码未改，Windows工作树line ending按实际文件hash记录；与旧8b58dd16…快照分开。仅重判既有串口不改ELF/盘/内核，结果和adapter/source hashes在platform-probe.5eyX04fc/adjudication-302f77a9。每组19接受仍带96/99未知，不能当完整支持或平台成绩。

### PIE/解释器与版本目标补充（2026-11-20）

直接读取[Linux v6.12 fs/binfmt_elf.c](https://github.com/torvalds/linux/blob/v6.12/fs/binfmt_elf.c)，原件SHA `b2607af6ac1522fd28a34902ba8c8bd101a1ce59a2beb4c4aad3ee97753d5bad`，用于load bias、解释器初始entry与AT_ENTRY/BASE/PHDR/NULL语义；只核对接口/布局，未复制实现。内核未宣称提供完整Linux auxv、AT_RANDOM或HWCAP。

原盘提取的真实libc字符串是Ubuntu GLIBC2.35。直接读取该版本[dl-sysdep.c](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/dl-sysdep.c)（SHA `05a4fe62386b1cbe50505f803744c9bf539d2bd6897fa90cdaf292e8829e95e5`）及[dl-osinfo.h](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/dl-osinfo.h)（SHA `49c16516b65b486f83a67286ed33eedf8b382b2e856083d009f99f4bbc307022`）：无VDSO版本note时读取uname.release并作最低Linux版本比较；[riscv/configure.ac](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/riscv/configure.ac)（SHA `4e12806d474e4bb0f07604e4f259529127300299f828761944ff566c380c25ed`）声明LP64基线4.15。核对用于明确ABI目标元数据，不复制LGPL实现、不把Ubuntu补丁包视为完全未改上游。原件仅在忽略logs，实际kernel-too-old及TLS失败日志见elf-runtime.md。

真实解释器来自同一已核验官方原盘的普通文件/glibc/lib/ld-linux-riscv64-lp64d.so.1，137216B；原件/readelf/hash清点run.f0cf6225。目录视图来自显式boot bind策略，源码/ELF/盘未改写；自写PIC链和iovec边界探针不是官方新用例或LTP得分。原失败版本/资源证据分列，未新增依赖或使用新版镜像。

### 2026-11-20 metadata/dirent与原盘来源

直接读取以下Linux v6.12原件，web工具连接失败后以Windows curl取得到忽略logs；仅核对字段/格式与语义，未复制文件系统实现或新增依赖：

| 原件 | SHA256 | 用途 |
| --- | --- | --- |
| [asm-generic/stat.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/stat.h) | 8c8b66ab62a09ed42e8793c82edbf4a18ba4362891f1ed91026933e1a6c8cedf | RV64 128B stat字段/有符号值/padding；原UAPI许可证GPL-2.0 WITH Linux-syscall-note |
| [ext4.h](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/ext4.h) | 3a3cdc0439c0c828176bd9f6bc5f25b041f273de29ee0b53c3970716052f114e | inode UID/GID/extra size/epoch/ns与类型相关高size规则 |
| [ext4/inode.c](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/inode.c) | a85d3c8a372212fabef113e9805c0101ec33dc02f7717b2f06bd6bfc40ecc4fa | huge_file特性及inode标志决定i_blocks高位和512B单位 |
| [kdev_t.h](https://github.com/torvalds/linux/blob/v6.12/include/linux/kdev_t.h) | 88c47d8d1979f2c0e11aca3ad52f07d8da574db821a5a2b17bf64c5495991015 | 匿名major0挂载minor的new/huge设备编码 |
| [fs/readdir.c](https://github.com/torvalds/linux/blob/v6.12/fs/readdir.c) | 6985af5159f094beab3d8c9c8ca870fd67907596a415230eb9b09b062bb17b56 | dirent64/8B对齐、count宽度、cookie及复制前缀路径 |

真实inode工具对照为固定镜像e2fsprogs debugfs1.47.0，时间fixture负输入拒绝与修正见设计/调试记录，不是新安装工具。自写metadata probe不冒称官方/LTP程序。

官方预编译资产来自[pre-20250615发布](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615)，API资产id264113517、284247048字节、官方发布SHA `2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087`；tag commit4b40ee92…与当前源夹具8b58dd16…分列，尚未应用checker或宣称源构建完全对应。原资产按其发行来源保留，不写入项目原创代码/许可证或Git；实际NotExecutable反证见platform-image-audit.md。

2026-11-20文件ABI：使用固定ref官方basic的open/read/dup/dup2/getcwd及库的generic syscall编号与原flags，原text.txt SHA `e1b4f9cb4864be469706f8ceb7b4a5e46b579e691da532fa702d35655df11ce8`作为外部测试夹具，保留来源不入内核。内核fd池/RAII/文件事件与自写fd probe为Codex本项目实现，无新第三方依赖或外部FS源码复制；ext4来源沿已有记录。readonly/error及尚未核验完整Linux子语义如实列于design/files.md，未声称符合所有LTP约定。

LTP早期来源盘点：同一固定官方套件ref `8b58dd16d26d30f7c74d48d5832d870d3051b703` 的ltp-full-20240524/VERSION、build-oscomp.sh、include/tst_res_flags.h、exit01/getpid01/getppid01及scripts/ltp/ltp_testcode.sh。只读Git对象，不修改参考检出、安装或引入内核依赖；逐文件GPL原声明归原作者。不是新建LTP上游版本声明，也不是运行结果；来源链接/需求和下一验收见ltp-plan.md。

2026-11-19进程 ABI 核对：直接取得 [Linux v6.12 kernel/exit.c](https://github.com/torvalds/linux/blob/v6.12/kernel/exit.c)，SHA256 `7c28bfc644117470b9cbe6d46c84580de98225755bbb227e61d638ea7104025d`（忽略日志linux-exit-v6.12.c）。核对kernel_wait4的pid_t/options宽度、INT_MIN及do_wait/release_task先于status put_user的错误顺序，纠正先前保留Zombie重试的假设。仅作行为依据，未复制GPL源码或引入依赖。raw clone220/wait4260、SIGCHLD17/WNOHANG1同时对照固定官方basic库及实际进程程序；自写directed probe不冒称官方源，详见design/process.md。

## ext4候选实验（未引入正式依赖）

2026-11-19稀疏边界复审：直接取得[Linux v6.12 extents.c](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/extents.c#L367)，核对ext4_valid_extent与排序验证的32位逻辑末端回卷约束，修正本项目初版u64放宽。原文件SHA ca997b4124cdfd81fe4124187ff00c8c0e325afa4f0b8926b40c17063dc6fd65保留于忽略日志；只核对字段规则，不复制FS实现或引入GPL依赖。合法洞的实际零读取另以e2fsprogs debugfs输出与原文/内核字节对照验证，详见design/ext4-ro.md。

2026-11-19启动策略来源：直接读取固定8b58dd16…的Makefile.sub（basic目录）、scripts/basic/basic_testcode.sh及顶层Makefile（musl/glibc组后缀）；只用于外部boot-plan目录/标签，不复制测例实现进内核。mkdir_.c/test_mkdir/mkdir_test.py和execve.c/test_echo.c的原marker差异按原文件记录在宿主清单；原C与checker均未修改。详见design/boot-plan.md、basic-baseline.md。

2026-11-19 timer接口核对：本地../ax-pci/vendor/sbi-rt 0.0.3/src/time.rs及riscv-0.14.0/src/register/sie.rs，用于TIME/FID/参数/清pending与STIE位号；不复制库实现，不引入依赖。在线规范工具连接失败，观测依据与未测分支见design/watchdog.md，不虚构在线核验。

2026-11-19：config/vendor-hidden/保存这11个包原清单登记的22份隐藏输入的原始字节，按原SHA256命名，原路径可由每包cargo-checksum.json回溯。用途仅为提交过滤后的精确恢复，许可与版权仍随原包，不作为本项目原创；不改包/文件校验值。实际恢复与过滤构建证据见delivery-build.md。

既有rsext4 0.1.0-pre.0/VCS4723849d…/包32c9e89b…仅放忽略的tests-artifacts/fs-candidate作宿主实验，原始包许可声明与缺文本记录见design/ext4-ro.md。Codex直接阅读mount/只读后端/错误输出后拒绝其未修订集成；它的overlay读取与缓存算法没有复制到本内核。后续自有只读格式解析须在代码注明实际格式资料来源，不能写作来源不明的自研完整ext4。

ext4格式常量的可用本地定义：既有../ax-pci/vendor/lwext4_rust/c/lwext4/include/ext4_types.h（外层包0.2.0/VCS0422ace7c91ca6639beec21c67819db8a14a324b），例如EXT4_FINCOM_FILETYPE/EXTENTS/64BIT/FLEX_BG与DIRDATA。Codex实际读该头定义纠正特性语义；只参考格式接口，不复制C文件系统算法、不引入该GPL库。镜像没有完整e2fsprogs结构头时，工具差分只能证明实际变化的位，不能证明未测试位或全部布局。新解析代码具体引用随修正补齐。

## 2026-11-24 定位向量 IO

- ABI/错误顺序核对 [Linux v6.12 fs/read_write.c](https://github.com/torvalds/linux/blob/v6.12/fs/read_write.c)：pos_from_hilo、do_preadv/do_pwritev、vfs_readv/vfs_writev。ignored logs/linux-v6.12-read_write.c SHA256 81883d53d3c5fc03f6bc96c3dc9ca85418f792f3aee698e8452c1da56753dbfc。仅行为核对，未复制GPL实现，内核为Codex自主代码；Web检索连接失败，直接下载固定tag primary源码核对。
- LTP行为参考固定 [20240524 preadv目录](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/preadv) / [pwritev目录](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/pwritev)，GPL-2.0-or-later，仅审阅而未移植到内核或替换被测二进制。ignored logs/ltp-preadv01.c SHA2393d05543ec0670bca476fcdc60140e3e91cce033f06b4ee31175b73edb9c5f、preadv02 b2a489c7cf6504f8870305d78b25a90ff579d064636621637044d6315f6f0a72、pwritev01 11f35c3f5f8d4c3ed4a3319961020808e54867bcff624929d6a97e0a5273437b、pwritev02 ecc1388f7659c8b5c97ec3572c333622111d4ab8b1ce4e177fc5863a4c1e058c。这些参考源码tag不冒充实际release二进制构建版本。
- 实际被测ELF/运行库仍来自pre-20250615原盘，原release/source_ref/输入hash与probe库映射适配逐run记录；未重编LTP。自有positioned-vector.c从本项目positioned.c扩展，不是官方计分测试。详见[阶段](stages/2026-11-24-positioned-vector-io.md)。

## 2026-11-24 LA FCC与官方LA原盘

[Linux v6.12 arch/loongarch/kernel/fpu.S](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/kernel/fpu.S)的sc_save_fcc/sc_restore_fcc证明FCC独立于FCSR。Web工具连接失败，raw站429，改用公开GitHub contents API取得固定tag源码，忽略副本logs/linux-la-fpu.S SHA03ae1ea0d9cee65dbf329924ea67df3157ab6543856046b90266bec87900c69a。仅核对指令/状态行为，不复制GPL宏；本项目自有内部8bit布局不同于Linux信号ABI8byte，未改vendor或宣称信号帧兼容。

[官方pre-20250615 release](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615)的LA资产id264111425、293268140B、发布digest sha256:3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b；API原文保留logs/la-fcc-local/release-pre-20250615.json。原盘/ELF是外部测试资产而非项目原创，不入Git、不改写；文件取得与实际运行结果按[FCC阶段](stages/2026-11-24-la64-fcc.md)记录，不能仅凭release元数据宣称校验或原basic通过。

## 2026-11-24 LA64 原盘基线

LA 原 loader 取自[pre-20250615 发布盘](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615)的 /glibc/lib，原字节和 readelf 摘要保存在忽略日志，未引入第三方内核源码。配套 checker 固定4b40ee92e8b594fb20e3957ebc2f79ad43aca538，核对内容无差异后离线执行。hash及镜像细目见[阶段](stages/2026-11-24-la64-release-basic.md)。

## 2026-11-24 ELF 解释器分段读取

解释器分段读取沿用本仓库 ELF64 验证、地址空间及 ext4 VFS 代码，无新第三方代码。真实输入和 checker 仍固定为 pre-20250615 发布及 4b40ee92…，未修改 ELF 或库。输入 SHA 和实测见[阶段](stages/2026-11-24-elf-interpreter-reads.md)。

## 2026-11-24 FAT32 挂载

MBR 字段按 [UEFI 2.10 §5.2.1](https://uefi.org/specs/UEFI/2.10/05_GUID_Partition_Table_Format.html#legacy-master-boot-record-mbr) 核对，原文 SHA256 `07cc611df2c9805e5f4d47a0004a831f1d8d52087d9375df81db2212f4d3d86c`。BPB、FAT32 簇分类和目录字段依据上游测例 fat32-info.md 引用的 [Microsoft FAT32 Specification](https://download.microsoft.com/download/1/6/1/161ba512-40e2-4cc9-843a-923143f3456c/fatgen103.doc)，下载文档 SHA256 `b17d66c796d9cd3070adf4ccbc00add5a8b6b6f5491fe8ea949df778fce60172`。未移植第三方实现。测例来源仍为 pre-20250615 盘及配套固定源，附加 FAT32 为独立自有夹具。[阶段](stages/2026-11-24-vfat-mount.md)

## 2026-11-24 LA64 LTP 核心三项

LA clone 槽核对 [Linux v6.12 fork.c](https://github.com/torvalds/linux/blob/v6.12/kernel/fork.c)、[LA Kconfig](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/Kconfig) 与 [RV Kconfig](https://github.com/torvalds/linux/blob/v6.12/arch/riscv/Kconfig)。后者选择 CLONE_BACKWARDS。下载的 Kconfig SHA256 分别 `2161025a6082955a7104280c5af90bcbefe3ca29a5879606a6a99cce8f3a3968`及 `f344838853cd008f9252d72a82b19a8e655d73d57431ae60fba71958f6e3c377`。仅核对 ABI，未移植源码。动态路径依据原发布 loader 字节，六 ELF 和实际库摘要在[阶段](stages/2026-11-24-la64-ltp-core.md)。

## 2026-11-24 LA64 启动页预算

只读提取 pre-20250615 LA 原 `/musl/lib/libc.so`，SHA256 `816cff1d1abbef3f1423bbce01a56f00c97b6ff8e20d49966c9d4b6d27e5e7be`，核对 `readelf` PT_LOAD 和发布夹具清单。未复制第三方实现。新测试只调整自有 ELF 的 BSS 段长度。[阶段](stages/2026-11-24-la64-startup-pages.md)

## 2026-11-24 LA 单次 ITIMER_REAL

用户态 timeout 路径参照 [LTP 20240524 tst_test.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_test.c)，SHA256 `455594f80df39dabf2c9d59b113ea6c25be0e0c2968d3b1b0e0442a9a98f2270`。ABI 原 [Linux v6.12 itimer.c](https://github.com/torvalds/linux/blob/v6.12/kernel/time/itimer.c) SHA `01bde7f9ac2916b6cb93b4c75de76295d648203737e378125da7c95c37afb1ac` 与 [asm-generic syscall](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h) SHA `aec51e459e2b113bcf8e16c99be09d5384fe3f4fa4a16100dfe0e71dbc0e172a`。仅作行为核对，不移植源码。[阶段](stages/2026-11-24-la64-itimer.md)

## 2026-11-24 msync

[Linux v6.12 mm/msync.c](https://github.com/torvalds/linux/blob/v6.12/mm/msync.c) SHA256 `f9130e4357f1a7d05f342c2cda3b61efbb1c85367558a62189a4299b6a523c62` 用于 flags、区间、锁页及文件同步行为核对。结合 [LTP 20240524 cleanup_ipc](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_test.c) 与实际原 ELF 审计确认用途。独立实现，未复制源码。

## 2026-11-24 wait4 资源统计

[LTP 20240524 wait4](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/wait4) 401/402/403 参照 SHA256 分别 `ae64933fbb1f551679d97eb75bdbd83776bc936054a5211901a6db4eebe27ca`、`61139b04b0a4d7778065f5383d7f60ad158628eb341effe80284169d1596749f`、`b98593090fba234d44037b1934098df9a4a2d2030b390bc74ea9926df7e5a4e2`。核对 [Linux v6.12 resource.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/resource.h) SHA `42f158b8dbdb7ad125a7d8c294e58a7f1a0a14107522fbaa2bb7fd92f1ba1922`、[exit.c](https://github.com/torvalds/linux/blob/v6.12/kernel/exit.c) SHA `7c28bfc644117470b9cbe6d46c84580de98225755bbb227e61d638ea7104025d` 与 [sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c) SHA `e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69`。仅行为和 ABI 参照，未复制代码；实际来源和证据见[阶段](stages/2026-11-24-wait4-rusage.md)。

## 2026-11-25 PID stat

[Linux v6.12 fs/proc/array.c](https://github.com/torvalds/linux/blob/v6.12/fs/proc/array.c) 和 [LTP 20240524 tst_process_state.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_process_state.c) 用于 stat 字段顺序和扫描约定，参照内容 SHA 及实际原 wait401 指纹见[阶段](stages/2026-11-25-proc-pid-stat.md)。独立实现，未复制 GPL 代码。

## 2026-11-25 clock_nanosleep

参考 [Linux v6.12 posix-timers.c](https://github.com/torvalds/linux/blob/v6.12/kernel/time/posix-timers.c)（SHA256 `0fa1d351877b13d5df44d293f4418b567db37aac95822ae88c0573e2565b92a0`）及 [hrtimer.c](https://github.com/torvalds/linux/blob/v6.12/kernel/time/hrtimer.c)（`ea0dadccd9a97c82a03b498cd7595a5f87715fb0e90d92b7aaf2507a0c12f2dd`）的时钟 ID、flags、复制和相对/绝对模式。原 LTP `usleep` 参照上条同版源码，实际参数来自原 ELF 串口审计。独立实现，未引用第三方代码。[阶段](stages/2026-11-25-clock-sleep.md)

## 2026-11-25 原时钟休眠小批

对照 [LTP 20240524 clock_nanosleep](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/clock_nanosleep)、[tst_virt.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_virt.c) 与 [tst_timer_test.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_timer_test.c) 核对样本分工、CPU 视图与采样预算。后两个 SHA256 分别为 `8458f2e65ef934a677dc5c26caba39638a75365634e5b69e94c622904b36426a` 和 `b3e96ebe1f93ed2a5ea230cfcede392308c113278308b609c652f6920248f41a`。Linux v6.12 `posix-timers.c` 用于核对 114 号查询的空指针和错误约定。独立实现，使用原发布 ELF 与原始运行库。[阶段](stages/2026-11-25-clock-probe-environment.md)

## 2026-11-25 默认终止信号

[Linux v6.12 signal.c](https://github.com/torvalds/linux/blob/v6.12/kernel/signal.c) SHA256 `e93c014e2354c8806dfe3504c4f274cab250df0251745e1fd9af9c60616e9326` 用于核对屏蔽期间的忽略信号和进程组发送汇总规则。[LTP 20240524 tst_sig_proc.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_sig_proc.c) SHA256 `313198e98aafcb98745a6d1bad24720d0fe777f37f1d5b0e964d320530b86973` 用于确认子进程发送失败会退出的路径。RV64 和 LA64 共用独立实现，未移植源码。[阶段](stages/2026-11-25-default-termination-signals.md)

## 2026-11-25 信号帧和 sigreturn

对照 Linux v6.12 [RV64 signal.c](https://github.com/torvalds/linux/blob/v6.12/arch/riscv/kernel/signal.c)（SHA256 `6f6601a6de02076878d7d1e8a3b08e99bc97dc3df0e5b92caea0a4634fb5672c`）和 [LA64 signal.c](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/kernel/signal.c)（`56d4512771330e2e8d76011c7e62169f77b960bde3b3c7dc1e5a1f9a2d640b4d`），以及 [RV UAPI ptrace](https://github.com/torvalds/linux/blob/v6.12/arch/riscv/include/uapi/asm/ptrace.h) 与 [LA UAPI sigcontext](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/include/uapi/asm/sigcontext.h)。相关 UAPI 用于验证实际布局，休眠 errno 与 rem 按本页此前记录的 posix-timers/hrtimer 行为确认。本项目独立编解码并保留各自的原始 trap 返回策略。

复现旧 musl 超时时核对 [musl v1.2.5 clock_nanosleep.c](https://git.musl-libc.org/cgit/musl/tree/src/time/clock_nanosleep.c?h=v1.2.5) 和 [usleep.c](https://git.musl-libc.org/cgit/musl/tree/src/unistd/usleep.c?h=v1.2.5) 的分流逻辑，使用镜像中原 release ELF 判定修复结果。[阶段](stages/2026-11-25-caught-sigint.md)

[原 nanosleep 小批](stages/2026-11-25-la-nanosleep.md)记录 LTP 20240524 三份参考源码的哈希及实跑镜像来源。使用原发布 ELF 与库，未移植 LTP 源码。

## 2026-11-25 零描述符 ppoll

核对 [LTP 20240524 kill](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/kill) 的 03、06、08 子进程逻辑。[musl v1.2.5 pause.c](https://git.musl-libc.org/cgit/musl/tree/src/unistd/pause.c?h=v1.2.5)（SHA256 `ec1c62598b74d44d81c64ea475e031b7cb307cacc8f5a70ff7baef8474ee0fd6`）和 [glibc 2.39 pause.c](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/pause.c;hb=glibc-2.39)（`0fd943a062ab90e69583e12570277f21f5b873c67ee05114f9811acfc503d1df`）均展示 asm-generic 的 ppoll 回退。[Linux v6.12 fs/select.c](https://github.com/torvalds/linux/blob/v6.12/fs/select.c)（`72c1bc009a59831c31af544cbc5f1aef0dde6e0b647522349bb08f7e1936de9c`）用于核对 mask、时间和 raw copyback 顺序。参考行为，内核代码独立实现。[阶段](stages/2026-11-25-empty-ppoll.md)

## 2026-11-25 管道 ppoll

[Linux v6.12 pipe.c](https://github.com/torvalds/linux/blob/v6.12/fs/pipe.c) SHA256 `a9c48d85993a1a5bc1c293f0dd8ea94e1f7cabe029d17e04a06faa60ade4ccf7` 用于确认读端 IN/HUP 与写端 OUT/ERR。对照 [vfs_poll 默认掩码](https://github.com/torvalds/linux/blob/v6.12/include/linux/poll.h) 和本页此前 select.c 的返回顺序。另查 [LTP 20240524 poll](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/poll) 的 01/02（参考文件 SHA256 `7e298199a3c435e8fe7a2cbdaa4ed9bb9e6f78946919ac6e619e71621f812f81`、`12a958fbd5ee9120d05e1b935cc5941063ab036955810ab73ed7f97ccffb2345`）与 [ppoll01](https://github.com/linux-test-project/ltp/blob/20240524/testcases/kernel/syscalls/ppoll/ppoll01.c)（`5f01623f2e82265938b10543b6c6df777019e53b8ea83b52c75602e492ae6bfb`）。独立实现，实际运行原发布 ELF。[阶段](stages/2026-11-25-pipe-ppoll.md)

## 2026-11-25 原生 pselect6

[Linux v6.12 fs/select.c](https://github.com/torvalds/linux/blob/v6.12/fs/select.c)（同此前 hash）与 [asm-generic syscall 表](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h) 核对原生 72、集合计数、HUP、EOF 和第六参数。对照 [LTP select_var.h](https://github.com/linux-test-project/ltp/blob/20240524/testcases/kernel/syscalls/select/select_var.h)（SHA256 `4cc5e9f195d4d4c497717f8ff78bf282d01191aa567f8875e267e26d88bd7a4c`）解释原 [select02/03/04](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/select) 的变体。参考 [musl v1.2.5 select.c](https://git.musl-libc.org/cgit/musl/tree/src/select/select.c?h=v1.2.5)（`a52f8e60ae644a7cb5fc77ec6d5e339dcf27b41d1a46196dc7eaf10d6058105c`）和 [glibc 2.39 select.c](https://sourceware.org/git/?p=glibc.git;a=blob;f=sysdeps/unix/sysv/linux/select.c;hb=glibc-2.39)（`001cdd27975a88a858b4155e6adb3e33d1011a25240610fd12d99146b125a4fc`）的分流。以上用于核对行为，实际编号以原 ELF 串口审计为准，未复制实现。[阶段](stages/2026-11-25-pipe-pselect.md)

## 2026-11-25 LA 原 pselect 小批

只读提取 `pre-20250615` 官方 LA 盘（`3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）中 `/glibc/ltp/testcases/bin/pselect01..03`（及 `musl`/各 `_64` 变体，内含调试路径 `/code/ltp-full-20240524/testcases/kernel/syscalls/pselect/pselect0{1,2,3}.c`），通过 `readelf`/`llvm-objdump` 离线核对 `.rodata`、`.data.rel.ro` `test`/`tcases` 表及入口指令流，并检索公开 [LTP pselect 目录](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/pselect) 用途；未修改任何官方 ELF/库/盘资产（`Restored vendor inputs: 0`），未新增第三方内核代码或外部 crate。[阶段](stages/2026-11-25-la-pselect.md)

## 2026-11-25 LA 原 pipe-io 小批（`F_GETPIPE_SZ` / `FIONREAD`）

对照本地容器/WSL Linux UAPI 头文件 `/usr/include/linux/fcntl.h`（`F_SETPIPE_SZ = (F_LINUX_SPECIFIC_BASE + 7)`、`F_GETPIPE_SZ = (F_LINUX_SPECIFIC_BASE + 8)` 即 `1032`）与 `/usr/include/asm-generic/ioctls.h`（`FIONREAD = 0x541B`），并核对 Linux `pipe_fcntl` 非管道 `-EBADF` 及 `pipe_ioctl` 对管道读写两端 `FIONREAD` 语义；只读查验 `pre-20250615` 原 LA 盘中 `/musl/ltp/testcases/bin/pipe{03,09,12}` 与 `/glibc/ltp/testcases/bin/pipe{03,09,12}` 的反汇编以确认 `pipe12` 的 `F_GETPIPE_SZ` 与写端 `FIONREAD` 调用，未改动原资产（`Restored vendor inputs: 0`）或复制 GPL 源码。[阶段](stages/2026-11-25-pipe-io.md)

## 2026-11-25 LA 原 pipe-sig 小批（`futex` 与捕获 `SIGPIPE`）

对照 Linux `<linux/futex.h>` 与 WSL 本地 Linux 实测行为核对 `FUTEX_WAIT`/`WAKE`/`WAIT_BITSET`/`WAKE_BITSET`、`FUTEX_PRIVATE_FLAG`、`FUTEX_CLOCK_REALTIME`（仅允许 `WAIT_BITSET`、否则 `-ENOSYS`）、零 bitset `-EINVAL`、负 `WAKE` 数量归零、`timeout` 先于 `*uaddr != val` 校验以及 `SA_RESTART` 下 `FUTEX_WAIT` 被捕获信号固定打断返回 `-EINTR`；依据 POSIX 与 Linux `signal(7)` / `sigaction(2)` 核对断管 `-EPIPE` 与 `SIGPIPE` 句柄/`SIG_IGN`/`SIG_DFL`/掩码推迟语义。只读反汇编 `pre-20250615` 原 LA 盘（`3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）中 `/musl` 与 `/glibc` `pipe02`/`08`/`11`/`13` 确认 `tst_checkpoint_*` `MAP_SHARED` `futex(98)` 调用模式；未改动原资产（`Restored vendor inputs: 0`）或复制 GPL 源码。[阶段](stages/2026-11-25-pipe-sig.md)
