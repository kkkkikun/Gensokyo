# Gensokyo 比赛内核开发路线与演进总览

> **2027 全国赛最新路线图**：见 [docs/roadmap-2027-national.md](roadmap-2027-national.md)（基于 `5e6eb69` / Phase 54，覆盖多核 SMP、可读写 ext4 + 8 GiB、Debian/BuildStorm、真实网络栈与 KeyDB、双物理开发板及现场赛与答辩复核准备）。

## 终态里程碑总结（Phase 0 – Phase 39，2026-12-26）

原定四周路线（11 月下旬至 12 月 27 日）已全部超额完成，并推进至 **Phase 39**：
- **功能完整性（Phase 0–27）**：先后打通双架构 `basic`（408/408，含第二块 VirtIO FAT32 `mount`/`umount`）、`busybox`（216/216）、`lua`（36/36）、`libctest`（`musl 217/217 × 2 = 434`）、`ltp`（四列 `20,487/0/0`，`1000/1000` 满额）以及 `unixbench`/`iozone`/`lmbench`/`libcbench`/`iperf`/`netperf`/`cyclictest`，实现 **12 套官方基准 × 双架构 × 双 libc = 24 组全覆盖通过**与功能分 **`2094 / 2094` 全满分**。
- **性能优化冲刺（Phase 14–39）**：完成剖析驱动的确定性 `-icount` 全栈优化（双架构纯汇编 Express 通道、自适应 Lazy FPU、两级惰性虚存、`Ext4PageCache`、`RoVma`/`SharedFileVma`、零拷贝 COW 管道/文件读/环回 TCP&UDP、陷内直切全家桶、RV64 `Zicboz`/`Zbb`/`Sstc` 与 LA64 `LASX`/`lddir`/`ldpte`、硬件 `W=0` 写保护洁净页快照记忆化与纯指令循环卸载）。
- **最新官网实测（Run 22 `74aaec8`）**：总分 **`2815.1168`**（功能 `2094.00` + 性能 `721.12`，167 支参赛队伍正常计分成绩第 1 名）。完整阶段索引见 [文档资产维护指南](documentation.md)，总报告见 [操作系统设计与分析文档](Gensokyo-设计与分析.pdf)，历次官网实测曲线见 [官网成绩对照](performance-scores.md)。

> 以下保留 2026-11-22 至 2026-11-27 早期阶段推进与初版开发路线历史记录，供过程溯源。

---

2026-11-27 Phase 3l 新增 `scripts/unixbench-probe.sh`（`unixbench-baseline`），在未修改内核的前提下于 RV64/LA64 × `musl`/`glibc` 原盘一次通过 8 类代表性 `UnixBench` 程序共 32/32（`unsupported=0`、帧堆平衡），完成官方 `pre-20250615` 全部 12 套基准的双架构覆盖。[阶段记录](stages/2026-11-27-unixbench.md)

2026-11-27 Phase 3k 补齐 `/dev/random`+`/dev/urandom`、UDP `connect`/`SO_REUSEADDR`/`MSG_PEEK`、`setsockopt`/`getsockopt`/`shutdown` 与捕获 `SIGALRM`，新增 `scripts/net-probe.sh`（`net-baseline`），本地验证 340 项宿主单测、双架构默认/`contest` Clippy、29 项脚本回归及 RV64/LA64 × `musl`/`glibc` 四组 `netperf`（5/5）+ `iperf3`（6/6）共 44/44 全量通关（`unsupported=0`、帧堆平衡）。[阶段记录](stages/2026-11-27-netperf-iperf.md)

2026-11-27 Phase 3j 在 `RootOverlay` 内缓存只读下层根节点与 `(dev, inode)` 键，使 RAMFS 路径查表免于重复读取下层 ext4 磁盘；通过 339 宿主单测、双架构默认/`contest` Clippy、RV64 `persistent-probe`，使同机 RV64 原盘 `lmbench` `Simple stat` 提速 23.4×（`2508.67 -> 106.99 µs`）、`open/close` 提速 15.2×（`2656.43 -> 174.27 µs`）、VirtIO 块请求减少 10.1×（`77,705 -> 7,702`）。[阶段记录](stages/2026-11-27-overlay-root-cache.md)

2026-11-27 Phase 3i 将 `MAX_FDS`/`MAX_OPEN_FILES`/`MAX_LIVE_PROCESSES` 扩至 `256/512/128`（堆上 `fd::Table` + 4-word 装箱 `SelectFds`），本地验证 338 宿主单测、双架构默认/`contest` Clippy、RV64 `nofile`/`pipe`/`proc-stat`/`fd` 探针，并在双架构 × 双 libc 原盘一次跑通 `lat_ctx` 全部 8 档（2–96 进程，32 行，`unsupported=0`、帧堆平衡）；同步锁定 `Overlay` 下层 ext4 查盘为整套 `lmbench_testcode.sh` 超时主因。[阶段记录](stages/2026-11-27-fd-proc-scaling-lmbench.md)

2026-11-27 Phase 3e 补齐下层只读文件只读 `MAP_SHARED` 与双架构捕获 `SIGSEGV` 页故障恢复（`si_addr` + `rt_sigreturn` 重执行），同冻结归档三连串行全过（`run.dVCOE5Po`/`run.RQCJQeRo`/`run.iZXx3VtU`）：双架构 × 双 libc 四组 `lmbench` 推进至通过 14 项（新增 `Protection fault`/`Pipe latency`/`Process fork+*`），并锁定下一组阻塞为单次文件写截断 `4096 B`（`write: wanted=8192 got=4096`）与 `sendfile(71)`，默认 8 组入口零回归。[阶段记录](stages/2026-11-27-ro-shared-sigsegv-lmbench.md)

2026-11-27 Phase 3d 完成 `lmbench` 双架构基线摸底（四组均通过前 9 项、`unsupported=0`，第 10 项 `lat_sig prot` 报 `mmap: Not supported`），修复 `mkdir("/")` `-EEXIST`、非 `/proc` 路径跳过 `refresh_proc`、接入捕获 `SIGUSR1`/`SIGUSR2` 及 `wait4` `SA_RESTART`（消除 `run.rxSLz3cL` 捕获的 `futex_wait02` `EINTR` 回归），最终同归档 `run.gYrkJPa0`/`run.p774p739` 全通过。[阶段记录](stages/2026-11-27-lmbench-sigusr-sarestart.md)

2026-11-27 Phase 3c 实现实时优先级调度（`sched_*`）、`mlock*` 与 `AF_UNIX` `socketpair(199)`，建立双架构 `cyclictest-baseline` 观测。RV64 `musl`/`glibc` 与 LA64 `glibc` 的四项 `cyclictest` 均 `success`（`run.8ASVkBSu`），默认 8 组入口零回归（`run.X2SzTJ6V`）；同步锁定 `hackbench` 400 进程触达 `MAX_LIVE_PROCESSES=64` 与 LA64 `musl` 用户态存根边界。[阶段记录](stages/2026-11-27-rt-sched-cyclictest.md)

2026-11-27 Phase 3b 实现 `Family` 作用域 SysV 共享内存（`shmget`/`shmctl`/`shmat`/`shmdt`）与 `sync(81)` 并补齐 LA64 `glibc` `/usr/lib64` 绑定；原盘 `iozone` 双架构 × 双 libc 四组共 8 条命令全部 `exited=0` 且 `unsupported=0`（`run.DwN40SJa`），默认 8 组入口零回归（`run.ackrfICY`）。[阶段记录](stages/2026-11-27-sysv-shm-iozone.md)

2026-11-27 Phase 3a 提升启动期 `FramePool` RAMFS 配额至 `8 MiB` 总量 / `4 MiB` 单文件并建立双架构 `iozone-baseline` 观测。RV64 `musl`/`glibc` 与 LA64 `musl` 的 `iozone -a -r 1k -s 4m` 输出完整结果行并 `exited=0`；四进程吞吐入口受 `shmget(194)` 阻塞，LA64 `glibc` 探针需补齐 `libc.so.6` 路径，默认 8 组入口无回归。[阶段记录](stages/2026-11-27-boot-ramfs-quota-iozone.md)

2026-11-27 Phase 2k 接通 Family 内 IPv4 回环套接字，原盘 musl `libctest` 双架构各 217/217。[阶段记录](stages/2026-11-27-ipv4-loopback.md)

2026-11-27 Phase 2j 接通动态 TLS 所需的单核 private expedited `membarrier`。双架构原盘各 215/217，动态 `tls_get_new_dtv` 转为通过。下一轮跟踪静态、动态 `socket` 的实际前置条件。 [阶段记录](stages/2026-11-27-membarrier.md)

2026-11-26 Phase 2i 接通 musl 原盘线程取消所需的定向信号 33 和 `/dev/shm`。双架构原盘各 214/217，五个取消相关项通过。下一轮定向跟踪动态 TLS 超时。 [阶段](stages/2026-11-26-thread-cancellation.md)

2026-11-26 Phase 2h 接入 `/dev/null`、`/dev/zero` 实际字符设备 I/O。双架构原盘各 209/217，两个设备相关用例的静态和动态变体均通过。下一轮先定位线程取消信号及阻塞取消点。 [阶段记录](stages/2026-11-26-memory-devices.md)

2026-11-26 Phase 2g 实装普通 `FUTEX_REQUEUE`，双架构原盘各 205/217。两个条件变量用例的静态与动态变体均通过。下一轮优先推进 `/dev/null` 与 `/dev/zero` 字符设备。[阶段记录](stages/2026-11-26-futex-requeue.md)

2026-11-26 Phase 2f 已接通 RTC 实时时钟和 realtime 绝对等待。双架构原盘 `stat` 时间戳断言失败清零，仍受 `/dev/null` 缺失阻塞。原盘定向运行确认两个条件变量用例命中未实现的 `FUTEX_REQUEUE`，下一轮推进等待者转移。[阶段记录](stages/2026-11-26-realtime.md)

2026-11-26 Phase 2e 接通同步信号等待与子进程退出通知。原盘 musl `libctest` 双架构各 201/217，runner 的信号等待错误清零。下一轮先验证 RTC 实时时钟与文件时间戳比较，并定位条件变量超时所用的 futex 截止点。[阶段记录](stages/2026-11-26-sigtimedwait.md)

2026-11-26 Phase 2d 的虚存增量已通过验证。双架构、双 libc 的 `libc-bench` 均完成 27 项，退出 0，未支持系统调用为 0。Phase 2 下一步以 `libctest` 静态与动态原盘基线为输入处理实际兼容缺口。[Phase 2d 接手记录](stages/2026-11-26-phase2d-libctest.md)

2026-11-26 Phase 2c（双架构时间片抢占、`SYS_MADVISE (233)` 与 `libctest` 首轮基线，未提交增量）已完成验证：在保持单核非抢占式内核不变的前提下实现 `10 ms` 多就绪线程抢占、定时阻塞截止点唤醒、超时线程诊断与 `SYS_MADVISE (233)`（`MADV_DONTNEED` 私密匿名页清零），并新增 `scripts/libctest-probe.sh`。同冻结归档五连一次全通过（`run.pfYoNPbA` `327` 宿主单测+纯 CPU 抢占探针、`run.1Fv8anN3` `contest-check`、`run.SSfxBlAY` 8 组零回归、`run.ETWWRKsn` 双架构 `/musl/libc-bench` 全 27 项 `Exited(0)` 且 `unsupported=0` 并精准打印 `/glibc/libc-bench` `tid=10/11 pc=0x38bfe` 超时现场、`run.UmP6KdaS` 暴露 `libctest` 子脚本缺 `#!` 与 `/bin/sh` 绑定）。下一步转向 Phase 2d：补齐 `/bin/sh` 绑定实跑 `libctest` 静态+动态全集，并针对 `arena.c` 大映射 `mmap` 攻克 `/glibc/libc-bench`。详见[时间片抢占与 `libctest` 基线阶段](stages/2026-11-26-preemption-libctest.md)。

2026-11-26 Phase 2b（可扩展用户虚存、按需栈增长与 `/proc/self/smaps` + `readlinkat`，未提交增量）已完成验证：`disk-suite` 堆扩至 `8 MiB`、用户虚存扩至 `64 MiB`/`49152` 页并完成 `O(log P)` 有序分页/游标分配/就地页表更新与 `8 MiB` 双架构按需用户栈增长，补齐 `SYS_READLINKAT (78)` 与 `/proc/self/smaps`。验证矩阵（`run.ItP85ggA` `326` 宿主单测、`run.LY5hYhwh` `vm-probe`、`run.8QPx2jRU` `la-user-check`、`run.Rsckwm0R` `contest-check`、`run.UOrNMtOO` `default-entry-check` 8 组零回归）全过，并在 `run.Dp9AHSkB` 使双架构 `/musl/libc-bench` **27 项全过 `exited=0`**、双架构 `/glibc/libc-bench` **`unsupported=0`** 且跑过 6 项 `b_malloc_*`（后因单核无抢占在多线程竞争阶段超时）。下一步转向 Phase 2c/3 抢占时间片调度、动态 `libctest` 基线摸底及按需提交拆分。详见[虚存扩展与 `libc-bench` 通关阶段](stages/2026-11-26-vm-libcbench.md)。

2026-11-26 Phase 2a（`Process` / `Thread` 显式拆分与 `CLONE_THREAD` 基础，未提交增量）已完成验证：将进程资源槽（64）与执行线程槽（128）解耦，接通双架构 `CLONE_VM | CLONE_THREAD`（`clone`/`clone3` `CLONE_SETTLS`、`clear_tid` 物理 futex 唤醒、`robust_list`、`GETTID=178`、`TKILL=130`/`TGKILL=131`）与多线信号/退出/`execve` 语义；同冻结归档串行通过 `run.I74QQ0dk`（`pthread-check` 322 宿主单测 + 双架构 `pthread-probe` + 全核心探针）、`run.ZoWtBDOW`（`contest-check`）与 `run.lt5BzIIf`（`default-entry-check run.OUXVQt2c` 8 组全过零回归），并在 `run.ziTEJ5Wn` 建立只读原盘 `/musl/libc-bench`（各跑通 5 项 `b_malloc_*` 后超时）与 `/glibc/libc-bench`（`unsupported=[78]`、大额 `refused heap requests`）基线。Phase 2b 转向解决 `2 MiB` 固定堆压力（`refused heap requests`）、`readlinkat(78)` 与多线程调度/动态 `libctest`。详见[线程与 `libc-bench` 基线阶段](stages/2026-11-26-threads.md)。

2026-11-26 Phase 1 收口验证完成（未提交增量）：修复 `musl`/`glibc` BusyBox `free` 数值偏差（`SYS_SYSINFO = 179` + 实时 `/proc/meminfo`），实现组作用域绑定与 `dmesg` 日志前缀隔离，并将 BusyBox/Lua 接入双架构默认 `config/boot-plan*.conf`。`run.RFIgoKBe`（`msync-check` 318 宿主单测）、`run.2LvJUUjp`（`contest-check`）与 `run.IupYd0hi`（`default-entry-check run.OUXVQt2c`）串行全过，双架构默认入口单次引导完成 8 组（Basic 各 30/32、LTP 各 8/8 `113 passed` `unsupported=0`、BusyBox 各 53/53 含真实 `free`/`df`/`hwclock`/`which ls`/`dmesg`、Lua 各 9/9、帧与堆全回收）。下一步可在用户审阅后提交 Phase 1，并进入 Phase 2（线程模型 / `libcbench` / `libctest` / 扩展 `LTP`）。详见[默认 BusyBox/Lua 阶段记录](stages/2026-11-26-default-busybox-lua.md)。

2026-11-26 Phase 1 验证完成。RAMFS 帧后端通过 `run.XP1lsSe3`，BusyBox/Lua 原盘四组在 `run.wdQm3pvG` 各得 53/53 和 9/9，四项实测缺口均核对到真实输出。证据和范围见[帧后端](stages/2026-11-26-ramfs-frames.md)及[原盘复测](stages/2026-11-26-busybox-compat.md)。

2026-11-26 Phase 1 进展。Phase 1a 已本地提交 `67a6aff`。双架构双 libc 原盘矩阵在 `run.Io3yz2tC` 每组 BusyBox 49/53、Lua 9/9，原盘验证入口可复用。剩余 `df`、`dmesg`、`which ls`、`hwclock` 和 RAMFS 文件载荷 FramePool 后端仍列 Phase 1 后续。[阶段](stages/2026-11-26-busybox-lua.md)

2026-11-26（Phase 0 完成，基于官网首轮结果 `448.41` 校准至 2026-12-27 总规划）：`c7b28fc` 官网已实证双架构 `basic 92`（仅单盘缺 `/dev/vda2` 的 `mount`/`umount`）与 `ltp 113`（总分 `448.410007155637`）；未提交 Phase 0 已将 RV64 `getitimer`/`setitimer` (`102`/`103`) 与 LA64 对齐并通过同快照双架构串行门（`run.Vlzlv44J`/`run.b6bnupdM`/`run.LfG4FYZR`）。围绕工程质量（宏内核通用语义、代码注释、完整阶段文档）与前十目标，未来 4 周按以下阶段推进（均保持单核、只读原盘与实际验证口径）：

| 阶段 | 时间窗口 | 主线能力与验证范围 | 核心约束与止损 |
| --- | --- | --- | --- |
| Phase 0（已完成） | `11.26–11.27` | 沉淀 `c7b28fc` 官网数据与 LTP 计分口径差异；RV64 `102/103` `itimer` 对齐与 `check-disk-suite` 协作睡眠超时修正；双架构回归 | 仅限文档与双架构单次 `ITIMER_REAL`，未下发新提交 |
| Phase 1 | `11.28–12.04` | 官方盘 `busybox` 与 `lua` 只读盘点及打通（真实目录、重定向、管道、子进程与通用 VFS/路径缺失）；将 RAMFS 文件载荷迁离固定 `2 MiB` 堆改用 `FramePool` 物理页 | 优先真实 POSIX/shell 语义与内存解耦，不做测例特判；若 `lua` 浮点/时间缺口超期先收 `busybox` |
| Phase 2 | `12.05–12.11` | `Process`（地址空间/FD/信号表）与 `Thread`（上下文/TID/调度状态）显式拆分，接入 `CLONE_VM \| CLONE_THREAD` 与 `TGID/TID` 边界，推进 `libctest`（musl）与 `libcbench` | 保持共享借用与清零不变量；不引入全面 SMP |
| Phase 3 | `12.12–12.18` | 页引用计数 COW `fork`、按需分页与时间片抢占调度，支撑 `lmbench`/`cyclictest`/`iozone`，并基于实盘反馈系统扩充 `Summary: passed` LTP 用例至 `boot-plan*.conf` | 每新增一簇须单步回归 `basic` + 既有核心集，防退化 |
| Phase 4 | `12.19–12.27` | 若前面余时再评估 `iperf`/`netperf` 网络栈或选择直接稳定收口；功能冻结、双构建与完整文档/AI/引用/演示视频材料整理 | `12.20` 起原则上只修正确性与交付阻塞，确保可复现提交 |

2026-11-25，双架构实现原生 pselect6。LA 原 select02/03/04 两套 libc 共六项退出 0，原 poll/ppoll 六项保持。tainted 与原盘缺分区结果保留。[阶段](stages/2026-11-25-pipe-pselect.md)

2026-11-24最新：RV/LA RAM 共享映射 msync 通过定向回归。同六原始 LA ELF 204条 TPASS、exit0、unknown0。原盘缺分区两项历史结果保留。[阶段](stages/2026-11-24-msync.md)

2026-11-24最新：LA core 原六 ELF 保持主体 TPASS/exit0。实际确认 [103,103,227]，支持单次 ITIMER_REAL 后仅余 msync。原盘 FAT32 缺分区结果保持历史证据。[阶段](stages/2026-11-24-la64-itimer.md)

2026-11-24最新：LA 启动预算调整后，原 core 六项均主体 TPASS/exit0，资源平衡，原 FAT32 缺分区结果保留。只复扫固定小批，未作全套裁定。[阶段](stages/2026-11-24-la64-startup-pages.md)

2026-11-24最新：LA 原 LTP 核心三项的 glibc ELF 全部主体 TPASS/exit0，musl 均越过固定地址窗，当前由 256 页初始预算拒绝。只跑固定小批，basic 原盘缺分区两项继续保留。[阶段](stages/2026-11-24-la64-ltp-core.md)

2026-11-24最新：真实 FAT32 mount/umount 已完成，原盘缺少 /dev/vda2，离线各30/32。另建夹具保留原 ext4 字节并提供 FAT32 第二分区，各32/32。区别见[阶段](stages/2026-11-24-vfat-mount.md)。

2026-11-24最新：LA 原盘借助解释器有界分段读取首次全部进入用户态。离线 checker 两组各30/32，仅 mount/umount 因真实挂载缺口失败。定向和双架构回归通过，见[阶段](stages/2026-11-24-elf-interpreter-reads.md)。

2026-11-24最新：FCC 固定服务器验收与双架构回归已完成。LA 原盘已实测，修复 /lib64 查找后下一共同阻塞是解释器文件大小，32×2项仍未进入用户态。优先实现有界 ELF 分段读。见[原盘阶段](stages/2026-11-24-la64-release-basic.md)。

2026-11-24最新复审：LA Stage3的FPR/FCSR以外尚漏FCC，已用本地实证修复fork/fresh泄露并通过相关本地门；固定服务器runner被审批拒绝，须先补验收再扩LA原盘。官方LA盘已取得、发布SHA匹配且xz完整性通过，状态与边界见[补正阶段](stages/2026-11-24-la64-fcc.md)。RV readv已完成，不重复此前已过机制。

2026-11-24 `readv` 阶段（Gemini）：已完成 `SYS_READV=65` 接入与阻塞管道/游标/别名验证，`readv01/02×2`（30 `TPASS`）、`preadv`/`pwritev×2`（42 `TPASS`）与 `core` 6 项均 `exited=0` 且资源平衡（`not_adjudicated`），`basic` 沿前轮 `run.c5e9e64b` 两组各 `30/32` 未重跑。见[readv 设计与 LA64 评估](design/readv.md)及[阶段证据](stages/2026-11-24-readv.md)：距离 12/27 约余 33 天，鉴于共用内核主干（约 85% 架构无关模块）已齐备而 LA64 仍为 0 用户/PCI 执行，**建议下一阶段直接启动 LA64 独立主线第一阶段（`rdtime.d`/`cpucfg` 时钟 + PLV3 用户陷入/返回 + `PGDL` 用户空间 + `user-probe`/`user-elf`）**，随后接 LA64 PCIe ECAM `VirtIO-blk` 与基线对齐，优先于继续 RV64 长尾或 `vfat` 挂载。

2026-11-24定位向量IO增量：8原preadv/pwritev ELF最终全部主体TPASS/exit0，写侧快照优化后定向门和core6保持，详见[阶段](stages/2026-11-24-positioned-vector-io.md)。basic最新实跑仍沿run.c5e9e64b两组各30/32，本轮不重复；readv/信号与LA用户/PCI仍是后续候选，不能以有限LTP批次推断省赛成绩或全部ABI兼容。

## 早期开发路线初稿（2026-11-19–24 历史快照）

2026-11-24当前未提交阶段：pread64/pwrite64显式位置IO已验收，新增8个原始LTP ELF均主体TPASS/exit0，core6保持；原basic匹配checker两组仍30/32，剩mount/umount，非官网分数。282 host/四Clippy及相关IO/共享/FD/管道回归与双构建通过。HEAD保持前序14提交末端00cb4ef…，本轮未提交；[阶段证据](stages/2026-11-24-positioned-io.md)、[交接](handoff.md)。下方旧状态按历史run解释。


2026-11-23 ELF 生命周期阶段后：已在 `shared-vm`、`job-control` 与 `elf-lifetime` 依次打通共享映射、进程组/会话/监督者与 ELF 启动缓冲回收，首批六项原 LTP 全部 `exited=0` 且主体 `TPASS`（未构成正式 LTP 评分），原始 `basic` 盘保持两组各 `28/32`。后续建议按真实新失败驱动推进：扩展更多原始 LTP 测例观察（含 `103` `setitimer`、`227`、`278` `getrandom` 等实际调用栈），或推进 `basic` 剩余四项（`execve`/`mount`/`times`/`umount`）及 LoongArch 64 用户态接入。

11/23接手后：258门与相关回归、原盘两组25/32保持；LTP四项由chown/chmod推进到共享结果区。优先下一阶段以真实MAP_SHARED公共机制解锁框架，先设计页/backing所有权、fork共享与释放/截断边界，再定向验证/重跑同六项。后续pid_max、getrandom、exec、LA链依据真实新阻塞继续，不把小批观测当平台分数。

11/23最新（未提交）：[动态链接与 POSIX 兼容设计](design/abi-compat.md) 已完成并经服务器验收（`run.CLVMSN8o` `abi-check`、`run.UAh9cp91` `persistent-check`、`run.rLFWu9JD` `smoke` 46+2 XFAIL），固定原始发布盘 RV `musl`/`glibc` 两组稳定保持 **25/32**（`run.88259493` + `adjudication-0b059318`）。重跑同批 6 个 LTP ELF（`run.587c3586`，非官网完整环境）全部穿过 `ld.so` 与 `/proc/meminfo` 与 `/tmp`：`musl exit01` 与 **`glibc exit01` 均已 `exited=0`**（打印 `TPASS`，`ltp_pass_count=null` 不计平台分），4 个 `getpid01`/`getppid01` 越过 `/tmp` 与 `clock_gettime(113)`，停在 `tst_tmpdir.c:287: TBROK: chown(/tmp/LTP_...,-1,-38): ENOSYS`（`176=getgid`/`54=fchownat`/`25=fcntl`/`278=getrandom`）。另纠正上一阶段把 syscall `135` 误记为 `rt_sigaction`（实为 `134=rt_sigaction`、`135=rt_sigprocmask`）。接下来优先评估 `getgid`/`fchownat`/`fcntl`/`getrandom` 以推进 `getpid01`/`getppid01`，并对照 `basic` 剩余 7 项缺口与 `loongarch64` 用户态/PCI/FPU 主线，不承诺剩余工期或最终分数。

前序节点（11/22，未提交）：[RISC-V 用户浮点现场](design/fp-context.md) 已完成并经服务器验收（`run.UALpfQw1` `fp-check`、`run.5BoagOGv` `smoke` 46+2 XFAIL），固定原始发布盘 RV `musl`/`glibc` 两组稳定保持 **25/32**（`run.e0228781`）。重跑同批 6 个 LTP ELF（`run.364395ce`）全部越过原 `cause=2` 启动浮点 fault：`musl exit01` 已输出 `TPASS`（因 syscall `135`［当时误记为 `rt_sigaction`，实为 `rt_sigprocmask`］ `ENOSYS` `TWARN` 返回 `Exited(4)`），`musl getpid01`/`getppid01` 阻塞于 `/proc/meminfo` `ENOENT`，`glibc` 3 项推进到 `ld.so` 报错 `libc.so.6: cannot stat shared object: Invalid argument`（`Exited(127)`，且 `unsupported=0`）；当前仍无平台级 LTP 通过数（`ltp_pass_count=null`）。接下来优先排查 `glibc libc.so.6` stat `EINVAL` 根因，并围绕真实阻塞按需推进 `rt_sigaction`、最小 `/proc/meminfo`、共享映射/`mmap` 及 `execve`；`loongarch64` 用户态与 PCI/FPU 仍为主要架构缺口，不承诺剩余工期或最终分数。

历史节点（11/22 早些时候）：pipe与阻塞恢复/有界调用配额验收完成，固定原盘RV两组各25/32。早期6个LTP ELF已进入U态但全部在压缩浮点store启动处fault，具体证据见stages/2026-11-22-pipes.md；不能记LTP通过。下一阶段优先补有独立隔离/fork验证的浮点现场，重跑这小批暴露后续harness缺口，再推进exec；LA用户/PCI仍为主要缺口，不承诺剩余工期或成绩。

11/22最新：跨程序/跨组增量RAM命名空间已默认启用，原盘两个basic组与源夹具均24/32，原盘不改、最终完整heap回收；见stages/2026-11-22-root-namespace.md。接下来聚焦exec/pipe与尽早少量原始LTP，同时推进LA用户/PCI；共享文件映射、父进程/时间/真实mount保留缺口，不因新增5项承诺赛果。

11/22最新增量：有界VFS后端与可写用户syscall已通过服务器真实RV/fork/错误回滚和完整回收，详见stages/2026-11-22-writable-files.md。开发/tmp按程序族释放，默认19/12/1保持。下一阶段聚焦跨程序持有量/生命周期与通用root可写策略，随后真实basic与少量原始LTP；LA、exec/pipe仍并列关键缺口。本阶段无新增Git授权，前次候选已发布，旧条目“等待发布”属于当时状态。

11/22官网反馈已收到：实际RV/LA命令都是1GiB/smp1；RV两个basic组66尝试，原参照checker两组各19，LA用户路径0；平台计分表未提供。本轮开始移植官方参考家族RAMFS组件，235宿主/双架构真实探针及过滤源码交付通过，尚未接用户可写FS。接下来优先VFS统一节点/挂载与写路径，LA用户/PCI执行链，exec/pipe和尽早小批真实LTP；网络大栈暂缓。选型理由与边界见porting-plan.md。

11/22候选已完成独立源码/产物验证，等待具体Git/平台操作授权，不因许可等待阻断后续获准实现。下一开发批次优先实际LTP小批暴露启动/harness缺口，RV可写文件层/exec/pipe共同机制，以及LA用户/trap/ELF/PCI盘路径；每批保留加载失败/BROK/CONF，不等全basic完成再接LTP，也不每次全跑。时间窗口沿用用户12/27截止，余35天，无法据有限19项承诺省赛成绩。

2026-11-22最新：线程登记/退出清理已完成。固定pre-20250615原盘（run.33d22ddc）66程序均实际运行，两组各19通过/12失败/1fault；匹配tag原checker接受的19项现unknown0、exit0且资源平衡，不是平台得分。234宿主/双Clippy/用户与线程/进程/恢复/VM回归、源夹具19/32保持；过滤隐藏文件/空缓存离线双ELF构建run.765dfce0通过。LA官方0、LTP未执行；默认协议run.9ed8e4b2也通过（两组/空盘/无盘/双启动）；公开候选文件清单已审阅，尚未暂存或获准提交。见[线程阶段](stages/2026-11-22-thread-exit.md)。

以下较早记录按其阶段快照保留，不代表当前状态。

最新VMA/启动熵阶段已取得原盘主程序运行与匹配tag checker的19/32接受（两组），但96/99登记接口缺失，完整支持仍未验收。接下来补真实登记和退出清理，再冻结初步候选作独立离线/默认启动/材料验收，不把原先源夹具计数或exit0当得分。可写FS/exec/pipe/共享VM、LA与LTP仍是后续实质工作，目标未缩减。

最新动态阶段：真实解释器链/auxv与原盘重跑已完成，源夹具仍19/32。原盘从66装载拒绝推进到66真实进入解释器；writev揭示版本元数据问题，修正明确ABI目标后又实证mmap/TLS分配阻塞。下一优先级为VMA/匿名映射、保护/回收及相邻接口，再由真实原盘错误推进；LTP和LA仍未验，初步可提交目标尚未达成。详见design/elf-runtime.md。

11/20原盘反馈改变最近优先级：源夹具已19/32、metadata/目录真实机制已验，但官方pre-20250615盘66 ELF均NotExecutable、U执行0；核心ET_DYN/PT_INTERP与静态适配有实质差异。接下来先推进PIE/解释器/auxv和真实启动链，再回到可写VFS/exec/其余机制，不能以夹具计数替代可提交性。总体37天校准窗口不变，LTP/LA/平台得分仍是未完成项。

2026-11-20进度：FD表/共享描述/只读路径已接，RV basic17/32（14失败+1fault、全部已跑）、LA0/32、LTP未运行。11/20–23主线已前进到真实open/read/dup/cwd，下一阶段须可写VFS、stat/getdents和exec，不把只读子集当整个文件层已完成。按原12/27计划余37天，仍不能据当前速度保证本届分数/门槛；校准窗口与取舍保持，见design/files.md。

## 2026-11-19 校准：先补共同机制，提前使用 LTP

按用户已给章程的12/27截止规划，11/19余38天；不是重新核实本届平台通知。RV磁盘静态程序、绝对预算、独立进程/等待及六进程原checker+原核心六项已验，LA仅构建/旧内核能力；LTP没有通过记录。当前最危险的缺口是FD/exec/映射、LA用户执行和真实平台资产，不能靠剩余日历承诺赶上或全面通过LTP。下表是推进目标，按实跑失败簇调整，不用加班假设替代进展。

| 目标窗口 | 主线与验收 | 到期仍阻塞时的取舍 |
| --- | --- | --- |
| 11/20–11/23 | FD/打开文件描述、只读路径/读/seek/stat、fork继承共享偏移及错误回收；exec替换/参数。定向basic后刷新矩阵；并盘点固定LTP版本/真实ELF/命令，尝试小批且保留加载失败 | 不等全basic完成才碰LTP；先消除实际ELF/启动ABI的共同阻塞，不逐项假返回 |
| 11/24–11/29 | RV基础mmap/文件与pipe阻塞，LA用户/trap/ELF/设备独立打通；LTP按memory/process/file失败簇扩展；准备可审阅平台候选 | 双架构基本执行是关键风险，网络/性能特性让路；平台提交仍须授权 |
| 11/30–12/06 | basic缺口、BusyBox最小命令/重定向、LA基础对齐；真实musl/glibc资产和静/动态需求分列 | basic/执行链未稳则暂停扩性能/网络，优先所有权、ABI和资源回收 |
| 12/07–12/13 | 按实际失败推进TLS/futex/信号/动态加载必要子集；LTP代表组常驻，扩大里程碑集 | 以共同根因收益排序，不以LTP项目数量驱动零散特判 |
| 12/14–12/20 | 候选广覆盖、完整集合/平台反馈、材料演示与复现 | 不新增大型子系统；留失败/XFAIL与明确未运行项 |
| 12/21–12/27 | 功能冻结、干净离线双构建、相关完整回归、获授权发布和视频/设计/AI材料 | 只修交付/正确性阻塞，不把平台日志缺失记通过 |

日常闭环固定为：原失败证据→按机制修复→单例/边界→关联小组→核心集合。公共页表/trap/进程等变更扩大相关回归，模块未变不重复整套；全basic/LTP仅在关键机制/候选里程碑运行。LTP须保留PASS/FAIL/BROK/CONF/WARN/timeout及条件缺失，不能沿用basic输出规则；固定版本、稳定ID/参数/前置和超时后再建失败重跑。每阶段同步文档/AI/来源，当前提交授权仍未取得。细节见testing-cycle.md、design/process.md和submission-readiness.md。

以下11/11初稿与历史证据保留；其“未实现/31项”是当时盘点，当前固定basic清单实际32项。

规划日期：2026-11-11。提交截止日期按用户提供章程的 2026-12-27 安排，约剩 46 天。

开发条件：实际由一人开发，AI 深度辅助；不假设挂名队友承担任务。每周可投入时间尚未确定，以下日期是推进目标，不是工期或通过率承诺。语言暂建议沿用 Rust，待开发者确认。

用户补充（2026-11-11）：去年国赛初赛实际一直为 `smp=1`；本届参数可能需要首次提交后才能知道。当前按单核推进，不把 SMP 作为前期任务。评测环境采用截图中的 `zhouzhouyi/os-contest:20260510`，在学校服务器上运行 Docker，减轻本地资源占用。

## 1. 这次希望得到什么

做一个自己能解释、修改、调试的 Linux ABI 兼容宏内核，并在比赛环境中形成可复现的有效提交。

“尽量从零”建议限定为：核心机制自主设计、逐步实现，允许使用边界清楚的底层库。不要把比赛前六周同时变成驱动、磁盘格式、网络协议栈和通用内核的全部重写工程。

- 自己实现：启动与陷阱集成、用户态切换、地址空间与用户内存访问、进程线程模型、调度与阻塞、资源生命周期、VFS/FD、syscall 语义。
- 可复用：寄存器/SBI 辅助库、ELF 解析器、堆分配器、VirtIO 驱动、ext4 实现，后期视需要接入网络协议栈。
- 使用第三方代码也要理解接口、内存所有权、同步约束及失败路径；锁定版本并记录来源与许可证。
- Starry/Vegar 用作问题索引和实现对照，不作为新项目骨架批量搬入。

## 2. 资料结论与适用范围

### 本地材料

1. `../ref/区域赛下发文件/2026年操作系统设计赛技术方案-中西部与华南区域赛.md`
   - 内核实现评分参考权重：代码通过率 40%，文档 20%，文档与注释工程规范 20%，AI 工具说明 10%，视频 10%。
   - 要求完整工程、构建环境 Docker 配置、设计分析文档、AI 使用说明、演示视频；第三方引用需声明。
   - 存在“至少有一次完整通过功能与性能测试的记录和有效成绩”的表述；是否指完成一次完整评测或要求特定通过门槛，需要向本届官方确认，本文不自行解释为全部测例通过。
2. `../ref/区域赛下发文件/操作系统设计赛-关于评审准则的进一步说明-终版.md`
   - 强调核心能力掌握、通用语义、可追溯开发过程、AI 使用透明。
   - 文档来源是全国赛补充说明；区域赛是否完整沿用，仍应确认。无论如何，通用实现和能独立解释代码都适合作为本项目标准。
3. `../ref/doc/初赛提交注意事项.md` 与 `oscomp.md`
   - 可用于了解 make all、两个 ELF 产物、ext4 测例盘、串口输出、主动关机和离线构建。
   - 有旧工具链、旧镜像、示例命令问题，不能直接复制当作当前环境事实。
4. `../ref/doc/内核项目初始化指南-T202510213995926.md`
   - 用作启动、链接脚本和早期提交演进的参考，不照搬最终目录、eBPF 或网络等特性。
5. `../ref/doc/内核项目初始化指南-UMI.md`
   - 适合参考项目如何从最小入口成长，不需要一开始复制其完整 workspace。
6. `../ref/doc/基于ArceOS开发的比赛OS-undefined-演进历程.md`
   - 明确是基于历史分析形成的推断资料，里面的引语、获奖归因、人员分工不作为已核实事实。
   - 将 ArceOS 一概称作“微内核”、称测例要求“单内核接口”的论述不准确。ArceOS 上游自述是模块化 OS/unikernel；Linux ABI 测试并不规定内核内部必须采用宏内核。
   - 可借鉴版本锁定、阶段验收、syscall 跟踪和稳定期，不照搬其技术结论。
7. `../oscomp-2027/04-往年测例/testsuits-for-oskernel`（官方测例仓库的本机检出）
   - 可用 ref 为 `origin/pre-2025` = `8b58dd16d26d30f7c74d48d5832d870d3051b703`，其中 `basic/` 为本项目计划的官方基础测例集合（31 个用例 + 官方判分脚本）；当前检出分支 `final-2026` 是决赛测例，不含 `basic`。
   - 官方 basic 用户程序为自带极简 libc 的静态 ELF64（入口 `0x1000`、LP64D），通过 `ecall` + `a7` 系统调用号访问内核；判分依据是串口输出中的 `========== START/END` 标记。
   - 尚未引入本项目仓库、未编译、未运行；引入方式与授权状态待确认，见 `docs/stages/2026-11-13-baseline-audit.md`。

### 本次查阅的上游资料

- 测例分支：https://github.com/oscomp/testsuits-for-oskernel/tree/pre-2025
- 本次读取时的分支提交：`8b58dd16d26d30f7c74d48d5832d870d3051b703`。这只是研究快照，不代表比赛指定提交。
- README 列出 12 组：basic、busybox、lua、libctest、iozone、unixbench、iperf、libcbench、lmbench、netperf、cyclictest、LTP。本地指标列表未列出 UnixBench，实际启用集合和权重需核对。
- Makefile 生成两种架构各自的 musl/glibc 目录；libctest 脚本同时调用静态和动态测试。因此静态 ELF 能跑只是早期里程碑。
- 上游构建说明：https://github.com/oscomp/testsuits-for-oskernel/blob/pre-2025/README.md
- 工具链来源：https://github.com/zhouzhouyi-hub/os-contest-image
- GitHub 当前 master Dockerfile 使用带补丁的 QEMU 10.0.2，和旧资料写的 9.2.1 有差异。开发环境直接采用用户指定的 `zhouzhouyi/os-contest:20260510` 对应内容，仓库 master 的变化不作为更换镜像的依据；已通过教育平台入口拉取并实测该镜像的两架构 QEMU 均为 10.0.2。
- ArceOS 定位：https://github.com/arceos-org/arceos

官网首页可访问，但没有据此核实本届区域赛全部最新通知。日期采用用户提供章程，技术边界采用本地文件与上游交叉核对后的暂定范围。

### 环境基线与首次提交后核对事项

- 本届是否要求 RV64、LoongArch64 均产生有效成绩，两个架构如何计分？先按双架构规划。
- 当前按 QEMU、`-smp 1` 开发；本届实际内存/核数/超时及架构计分在首次提交后核对，不阻塞内核启动开发。不将全国赛实板要求自动加入区域赛范围。
- 先使用指定镜像和 pre-2025 测例；实际启用集合、计分方式、有效成绩门槛以及平台使用的测例版本，在平台能提供结果后核对。
- 用指定镜像记录 QEMU、Rust、GCC 版本和镜像 digest；对实际 ELF 使用 readelf 检查机器类型、解释器、动态依赖及 ABI。
- 复现官方启动参数。旧 LoongArch 示例混用了 PCI 设备与 MMIO 总线名称，需检查实际 QEMU 配置，不能据此设计驱动。
- 不因为参考文档附有命令，就自动执行拉镜像、格式化磁盘、特权容器或上传操作。

## 3. 技术路线

### 从小而完整的宏内核开始

第一阶段采用同步调用、单核调度、清晰的锁与等待队列，不引入全内核 async、微内核 IPC、复杂可插拔框架。

单核是开发阶段的简化，不代表已经满足评测多核要求。启动多 hart 时先安全停驻辅助核，后续根据正式要求推进 SMP。

去年 `smp=1` 是采用此开发顺序的经验依据，不表述为今年已核实的参数。单核仍存在中断与阻塞/唤醒的同步问题，不能因此省略状态管理。

建议先用一个 kernel crate，按职责设目录；只有接口稳定、确实有复用价值时再拆 crate。

```text
kernel/src/
  arch/{riscv64,loongarch64}/  启动、trap、寄存器、页表和切换的架构细节
  mm/                        物理页、地址空间、映射区间、用户内存访问
  task/                      进程、线程、调度、等待与退出回收
  fs/                        VFS、路径、FD、ext4 适配、设备和管道
  syscall/                   ABI 解码、参数验证、返回值和结构体布局
  drivers/                   设备发现、VirtIO MMIO/PCI 适配
  sync/                      锁、等待队列、唤醒机制
scripts/                     构建、运行、回归和日志整理
config/                      可在构建时生成隐藏目录配置的非隐藏源文件
docs/                        设计、调试、AI 记录和参考来源
```

### 尽早确定、避免后期返工的几个语义

- Process 持有地址空间和进程资源，Thread 持有执行上下文与调度状态。早期只有一个线程也保留区分，后续 clone/futex 不必重写全部模型。
- FD 表项引用 open file description，打开文件对象持有 offset 和状态；dup/fork 后共享规则应明确，不能简单复制路径和偏移。
- 地址空间记录映射区间、权限和后备对象，不只保存页表。初期 fork 可复制页，COW 在生命周期正确后增加。
- copy_from_user/copy_to_user 统一检查用户地址、跨页访问与错误返回。不要将任意用户指针直接变成长期 Rust 引用。
- syscall 层负责 ABI，机制放在 mm/task/fs；未实现调用返回明确错误，不默认返回成功。
- 阻塞、入队、释放锁、唤醒之间的顺序要写出不变量；不要持有自旋锁睡眠，不要把用户可触发错误变成内核 panic。
- ELF 路线先静态，再 PT_INTERP/动态加载器和正确的初始栈、auxv、TLS。记录两架构 ABI 结构体布局和浮点上下文要求。
- 文件系统先接入 ext4 读取测试程序，再补写入和目录变更；不另外实现一套 FAT32 再迁移。

## 4. 按依赖推进，而不是按 syscall 数量推进

主路径：启动与调试 → trap/页表/用户态 → 进程切换与退出 → 磁盘/VFS/ELF exec → fork/wait/FD/pipe → 官方 basic → shell/BusyBox → 动态加载、线程、信号 → 更广测试。

| 层级 | 目标 | 前置能力/注意事项 |
| --- | --- | --- |
| P0 | 自写用户态 hello、两个任务交替运行 | trap、用户页表、write/exit、调度、异常隔离 |
| P1 | 官方 basic 从少量到全部审计 | ext4、execve、fork/clone、wait、mmap、路径/FD、pipe、时钟和挂载语义等 |
| P2 | BusyBox shell 与 Lua 的可用子集 | ELF/libc 启动、读写文件、目录、重定向、pipe、fork/exec；Lua 还可能暴露浮点和时间问题 |
| P3 | libc-test 与较广 musl/glibc 程序 | 动态加载、TLS、clone、futex、信号、mmap/mprotect 与 ABI 边界 |
| P4 | I/O、系统基准、LTP 子集 | 按失败根因补能力；不把“可启动测试程序”当作“测试已通过” |
| P5 | 网络、实时性和性能扩展 | 按实际评分及剩余工时决定；网络需 socket、协议栈、驱动、阻塞/事件配合 |

这是开发顺序，不是宣称各组难度固定。LTP 可从早期就挑小用例验证错误路径，不等最后才使用。选择阶段性支持范围与伪造成功结果有本质区别：运行真实程序、保留真实失败、修复通用机制。

### 验收与调试从第一天开始

- 每次新增机制都有一个小用户程序作验证，不以几千条大测例日志作为唯一反馈。
- 高价值回归：fork 后父子内存隔离、dup/fork 的文件偏移共享、pipe EOF 与关闭顺序、wait 回收、非法和跨页指针、反复 exec/exit 的资源回收。
- 支持 syscall trace，包含 pid/tid、调用名、关键参数与返回值；trap 日志包含 PC、原因、故障地址。日志可关闭，不破坏测评输出协议。
- 每次回归记录 commit、架构、libc、套件、通过/失败/超时/未运行、首个失败原因和日志路径。
- 对变体参数、不同文件名、重复运行、资源耗尽进行检查，验证实现具有通用性。
- 比赛输出标记只包裹真实执行结果；没有运行的测试不输出成功。套件串行运行，结束后主动关机。

## 5. 到 12 月 27 日的阶段安排

| 日期 | 主要目标 | 可见验收结果 |
| --- | --- | --- |
| 11/11–11/15 | 锁环境；RV 启动、串口、panic、关机、GDB；建最小 LA 启动路径 | 两架构启动日志；RV 可调试；环境版本记录 |
| 11/16–11/22 | RV 页表、物理页、trap、用户态、最小调度；接块设备和 ext4 | 用户 hello/exit；磁盘读出的静态程序运行；LA 启动能持续构建 |
| 11/23–11/29 | RV fork/exec/wait、FD/路径/pipe、基础映射；推进 LA 用户态和设备路径 | RV basic 有可重复结果；LA 用户程序运行；争取首次平台有效评测 |
| 11/30–12/06 | basic 查漏；BusyBox/Lua；补 LA 同等基础能力 | 两架构 basic 回归；shell 能执行简单命令和重定向 |
| 12/07–12/13 | 按实际 ELF 需求推进动态加载、TLS、线程/futex、信号 | musl/glibc 分开记录；libc/LTP 小用例揭示的语义缺口有列表 |
| 12/14–12/20 | 扩大覆盖、处理高影响错误，选择一个扩展方向 | I/O/系统基准或网络的一条完整能力链；双架构回归 |
| 12/21–12/27 | 功能冻结、离线复现、平台提交、设计文档与视频 | 从干净源码构建、完整评测日志、可展示版本及交付材料 |

这是一份紧凑的单人计划，尤其动态加载、信号和线程不保证一周全部完成。未知工时下不承诺覆盖比例。每周结束根据真实结果重排，不为了守日期虚报完成。

一旦平台允许且已能生成所需启动产物，就尽早做一次真实提交以获取构建/启动日志和实际参数；即使暂未取得有效分数也有诊断价值。此举不等同于已经满足有效成绩要求，后续仍需形成真实有效成绩。

### 延期时的取舍

- 11/22 仍不能运行用户程序：减少同期任务，先打通 RV 用户态到退出的闭环；保留 LA 启动构建，推迟扩展。
- 12/06 basic 和 shell 仍不稳定：取消新性能优化、网络与高级特性计划，把时间放到内存、进程和 FD 生命周期。
- 12/13 动态加载或线程链条尚未跑通：缩减高级套件覆盖预期，如实记录，不用假返回值替代机制。
- 12/20 以后原则上不做大重构，仅修复影响构建、正确性或提交的缺陷。
- 如官方确认双架构/SMP 是硬门槛，优先保住门槛，扩展套件让路；实板仅在确认区域赛要求后安排。

第一周后用实际投入和完成速度校准剩余计划。若只能投入较少课余时间，基础闭环和交付应优先于全部高级套件。

## 6. 与 AI 配合，但保证自己掌握内核

每个模块采用同一个循环：

1. 自己先写半页设计：数据所有者、状态转换、关键不变量、失败与回收路径。
2. AI 帮助查规范、挑设计漏洞、提出边界测试；关键结论回到规范或实验验证。
3. 一次只推进一个可验证的行为，避免一次生成整个 mm/task/fs 子系统。
4. 读懂代码后亲自跟踪一次关键路径，例如 trap → syscall → wait queue → wakeup → 返回用户态。
5. 用测试、GDB、日志解释结果；先定位根因，再决定是否采纳 AI 补丁。
6. 做一次小改动验证掌握程度，例如修改轮转策略、改变映射权限或新增错误分支，并预测结果。
7. 提交代码与简短记录：AI 做了什么、自己如何确认、仍有哪些限制。

建议逐步维护：

- `docs/design.md`：架构、对象关系、不变量和取舍。
- `docs/debug-log.md`：现象、假设、证据、根因、修复与回归。
- `docs/ai-usage.md`：工具/实际模型版本、日期、用途、代表提示词或交互引用、采纳范围及验证结果。未知版本如实写未知，不猜测。
- `docs/references.md`：引用来源、版本/commit、许可证、引入目的、改动范围；源码引用位置也保留说明。

上述文档随着实际开发产生，不预先编造过程、队友贡献或 AI 验证结论。提交记录围绕完整小功能和真实修复，不靠无意义提交凑数量；全国赛提交次数规则是否适用区域赛另行确认。

## 7. 第一批具体工作

1. 按单核和指定镜像推进，记录首次平台提交后需要核对的事项。
2. 在学校服务器上准备指定镜像并记录版本；锁定可用 Rust 工具链和目标，准备离线依赖及非隐藏配置源。
3. 建立最小项目：链接脚本、入口汇编、串口、panic、关机、Makefile。此时先不引入完整参考 OS。
4. 保存第一份启动日志并能在 GDB 中断到入口；LA 尽早有启动烟雾检查。
5. 写第一份地址空间/进程对象设计，再推进用户态 hello。

## 8. 服务器承担构建与回归

已通过本地 WSL 的现有 SSH 密钥连接用户指定的学校服务器；Windows 自带 SSH 未通过认证，后续优先使用 WSL 的 SSH，不需要导出 Xshell 保存的密码。

2026-11-11 只读检查结果：Linux x86_64，128 个逻辑 CPU，约 295 GiB 内存，约 754 GiB 磁盘可用，Docker 29.8.2 可用，rsync/git 可用。这是当前登录环境可见资源，不据此假定全部可独占。

- 本地：编辑、阅读、代码审查、轻量检查，按需保留启动调试能力。
- 服务器：指定 Docker 环境内编译，创建测例镜像，运行 QEMU 和完整回归，保存日志与构建产物。
- 初期单次构建建议限制 8 CPU、16 GiB 内存；正式测试内存以评测参数为准，按实测调整容器上限。
- 每个 QEMU 实例默认 `-smp 1`。服务器多个核心用于并行编译和隔离的独立回归实例，不会自动变成内核 SMP 支持。
- 测例套件在同一实例内仍按规则串行；并行实例使用独立可写磁盘副本，避免 ext4 镜像被并发写坏。
- 构建缓存放在源码快照外，记录源码版本、镜像 digest、测试镜像校验值、启动命令和输出。之后补充从干净目录离线构建的验收。
- 普通编译和 QEMU 运行无需预设使用特权容器；只有确需挂载制作文件系统时再采用合适的权限或无需挂载的制作工具。
- 服务器地址、密钥、代理配置不进入准备公开的项目源码；连接参数放在本地环境或个人 SSH 配置中。

环境准备记录：服务器直连 Docker Hub 曾被重置，但用户提供的教育平台资料指向另一条可用路径：`docker.educg.net/cg/os-contest:20260510`。该地址已能读取清单并开始下载，不需要先修改 Docker 守护进程或全局代理。

已交叉读取两个仓库的镜像元数据：

- Docker Hub：`zhouzhouyi/os-contest:20260510`，manifest digest 为 `sha256:85dec949df7cef41fd03d30c6ad69f952204540e18d2c62bced9d2e262fef12d`。
- 教育平台：`docker.educg.net/cg/os-contest:20260510`，manifest digest 为 `sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。
- 两者的 config digest 完全一致：`sha256:60e9bfa0ecdc6be93d9beb6b1d249f34163b08e32e97f090590a93a92e9357ac`。配置中也记录未压缩文件系统层的摘要，因此不能只凭不同的 manifest digest 判断镜像运行内容不同。此服务器 Docker 29.8.2 的 inspect Id 字段实际返回 manifest 摘要，应结合 RepoDigests 和远端清单核对。
- GitLab 本身是 Dockerfile 与工具链源码/归档仓库，其 master Dockerfile 使用 QEMU 9.2.1；不必据此重新构建或推断预构建镜像实际版本。

镜像已拉取成功，本地 RepoDigests 与教育平台清单一致。已启动无网络、无主机目录挂载的临时容器，确认 Ubuntu 24.04、两架构 QEMU 10.0.2，以及默认 nightly-2025-01-18 工具链。详细版本与固定摘要见 `docs/evaluation-environment.md`。

当前采用镜像已有的 nightly-2025-05-20 和两个整数内核目标。已实现双架构启动、致命同步异常、启动内存发现、物理页分配/回收、内核分页、连续帧/拥有型句柄及固定 2 MiB 内核堆；四十八项 QEMU 中四十六项通过、两项 LA NX 为明确记录的已知模拟器失败，另有二十四项宿主测试、ELF、格式与双架构默认特性 Clippy 通过。未另行安装工具链，尚未运行比赛测例。

可回收帧对象/最小堆已完成；接下来迁移内核高地址布局、物理访问与异常/重填栈，再推进用户地址空间、陷入返回和最小用户程序。当前恒等映射不可直接当作 Linux 用户地址空间使用；LA 的重填栈契约也必须随地址布局调整，现有堆指针不能在不兼容映射下直接沿用。该顺序补全启动与用户态之间的内存生命周期，不把已知模拟器失败伪装为已验证兼容。

2026-11-13 的前置盘点复现了该基线（`run.AL5ryz9Y` 46 项 QEMU 通过 + 2 项 LA NX 已知失败；`run.8aywyNtX` 24 项宿主测试），确认本地官方 basic 材料版本与构建入口，实际 ELF ABI 仍待产物核对。指挥方审查后决定先验证受限地址范围的 RV 单进程用户态、独立地址空间、陷入返回与 write/exit，再用 initrd 接入官方 ELF 小子集。用户区需显式限制、统一校验，地址空间和帧生命周期不能靠永久泄漏实现；高地址内核、统一物理访问和 LA 重填栈仍列入后续布局工作，但不是 ISA/Linux ABI 对 fork/ext4 的硬性前置。当前只是下一阶段决策，尚无用户态能力，也未运行官方测例。固定 ref 的外部测试快照不直接纳入项目 Git 历史；initrd 实验不代表比赛 ext4 路径通过。证据与审查修正见 `docs/stages/2026-11-13-baseline-audit.md`。
### 2026-11-14：受限用户态阶段已验收

上述受限 RV 用户态计划已形成实际机制并通过指挥方源码/证据审查：`run.pcMXh1Nk` 与 `run.bjCd1kpv` 同 dirty 快照 `8f4f4afa…`，原标准 46/2 保持，新增三轮六场景、两定向检查（RV debug/release）和嵌套陷入验证通过。LA 仍无用户态，FPU 关闭，没有官方 basic 结果。当前设计见 `docs/design/user-mode.md`，两次超时与失败修正保留在阶段记录。下一步先构建并核对固定 ref 的真实官方 write ELF、实现有界验证，再接 initrd 装载执行；不同时扩展 fork、文件系统或更多 syscall。
### 2026-11-14：首个官方源基础用例闭环

最终`run.YAr1ptH0`（dirty归档`230534ee…`）在服务器完成真实write→exit0→原checker2/2、55项宿主检查与标准46/2/新探针回归。此次初步目标按单个用例里程碑收口：官方pre-2025固定源，明确静态非PIE/关闭build-id适配，initrd投送；其他30个basic仍未运行，没有比赛平台成绩。记录见`docs/design/elf.md`与阶段索引，未经授权未提交。下一阶段可依机制依赖推进pid/时钟/堆系统调用与更小basic子集，再做调度/fork/wait、磁盘/文件系统及execve；不把这些尚未实现的能力写成已完成。

### 2026-11-15：当前进展与下一条能力链

上文按日期保存的“31项/其他30项”和首例收口记录有误数与过早终结，已在接续阶段明确纠正；固定run-all为32项，整体目标从未因单例达成。当前已审RV6/32、LA0/32，nanosleep为单任务轮询，完整证据见接续阶段与design/time.md。下一步核对磁盘设备入口和可复用库的DMA/页表契约，再推进只读块设备/ext4/FD，不用增加常量返回代替核心机制。此前路线表日期是规划，不是完成承诺或本次计分条件。
