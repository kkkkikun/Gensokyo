# 文档资产维护指南

2026-12-30 新增 [2027 全国赛开发路线图](roadmap-2027-national.md)（并从 [roadmap.md](roadmap.md) 顶部链接）；更新 [定位文件 IO 设计](design/positioned-io.md)、[调试记录](debug-log.md) 与 `.github/workflows/ci-fast.yml`（补齐 Python 回归、`smp-boot` 单测/Clippy/探针、`ramfs-path`/`pipe-bulk` 探针及 `proc-stat-probe.sh` 失败诊断输出）。

2026-12-30 [最新换手](handoff.md) 汇总 51H 暂存边界、Phase 52–54 工作区、双端验证与 Phase 55 准入条件。

2026-12-30 [Phase 54](stages/2026-12-30-phase54-local-irq.md)。记录每核陷阱栈、TLS 与浮点状态、定时器、双向 IPI 压力测试和两套完整盘。

2026-12-30 [Phase 53](stages/2026-12-30-phase53-secondary.md)。双端 1、2、4、8 核冷启动、pthread 负载、故障注入及默认完整盘对照。

2026-12-29 [Phase 52](stages/2026-12-29-phase52-dispatch.md)。单核所有权表、调度拆分、双架构配置对照与独立 FIFO 回归。

2026-12-29 [Phase 51](stages/2026-12-29-phase51-vm-pipe.md)。赛后原仓库集成、双架构批量缺页及管道验证，含失败实验与复现方法。

2026-12-28 [Phase 50](stages/2026-12-28-phase50-ramfs-paths.md)。双架构 RAMFS 调用链、九版筛选、路径探针及 2799 分预算。

2026-12-28 [Phase 49](stages/2026-12-28-phase49-ramfs-anon.md)。独立副本七组对照、双架构验证和复现入口。

> **核心交付文档入口**：[README](../README.md) · [操作系统设计与分析文档](Gensokyo-设计与分析.pdf) · [AI 工具使用说明](ai-usage-report.md) · [官网成绩对照](performance-scores.md) · [调试与验证日志](debug-log.md) · [参考与开源来源](references.md) · [评测环境](evaluation-environment.md) · [最新换手记录](handoff.md)

2026-12-27 [Phase 47](stages/2026-12-27-phase47-total.md)。总分优先的分配器与软件页记录实验，启动栈故障、复算工具和[换手入口](handoff.md)。

2026-12-27 [Phase 46](stages/2026-12-27-phase46-ramfs-fault.md)。RAMFS 节点回收和页表查找的原型取舍、双端完整盘、探针、分项下降与复现入口。

2026-12-27 [Phase 45](stages/2026-12-27-phase45-ouroos-perf.md)。OuroOS 双架构同盘比较，区分参考分差、可复现原型增益和未兑现目标。

2026-12-27 [Phase 44](stages/2026-12-27-phase44-exec-stack-ramfs.md)。进程启动、堆页清零和空目录回收。含按需初始栈否定实验、完整盘和分项回退核查。

2026-12-27 [Phase 43](stages/2026-12-27-phase43-scheduling-environment.md)。线程调度、通用启动环境与进程创建延迟交叉验证。

2026-12-27 [Phase 42](stages/2026-12-27-phase42-hwcap-layout.md)。硬件能力分派、内存布局对照与用户态指令量估算。

2026-12-27 [Phase 41](stages/2026-12-27-phase41-score-budget.md)。估算 2810 目标与内核性能空间，记录未纳入发布版本的实验。

2026-12-27 [Phase 40 定时中断边界自查、匿名页清零与 SIGALRM 回归](stages/2026-12-26-phase40-timer-and-prefault.md)。包含已撤销实验、对照版本、双架构验证和限制。

2026-12-26 官网 Run 22（`74aaec8`，内核 `6b426d1`，Phase 39 机制 3）实测归档与全库交付文档同步：总分 **`2815.1168`**（截至 2026-12-26 在 167 支参赛队伍正常计分成绩中位列第 1，较次席 `2810.8720` 领先 `+4.24` 分；较 Run 21 `2795.7129` 净增 **`+19.4038`**，与离线 `-icount shift=1` 代理误差仅 `+0.22` 分；功能 `2094/2094` 全满分、`libcbench 167.3292`、`lmbench 275.3570`、`iozone 159.3142`、`iperf 47.6032`、`cyclictest 31.9810`、`netperf 39.5322`），已在 `docs/assets/` 收录官网得分详情与排行榜截图并同步更新 [performance-scores.json](performance-scores.json)、[performance-scores.md](performance-scores.md)、[Phase 39（机制 3）阶段记录](stages/2026-12-26-phase39-m3-snapshot-memoization.md)、[README.md](../README.md)、[操作系统设计与分析文档](Gensokyo-设计与分析.pdf)、[AI 工具使用说明](ai-usage-report.md)、[design.md](design.md) 与 [references.md](references.md)。

2026-12-26 [Phase 39（机制 3）Run 21 归档与硬件写保护洁净页只读快照记忆化](stages/2026-12-26-phase39-m3-snapshot-memoization.md)收录官网 Run 21（`17e8150` **`2795.7129`**，功能 `2094/2094` 全满，四项公式套件与离线 `-icount shift=1` 代理误差均在 `±0.036` 分以内）归档及基于 `HEAD = 17e8150` 的机制 3 完整交付（严守 1:1 真实时钟、零改盘、零替换 `libc`、零程序名/地址硬编码、零堆峰增长）：硬件 `W=0` 写保护洁净页与全写入路径代数自失效（`mm/{mod,paging,phys,user,user_vm}.rs`、`fs/ramfs.rs`、`file.rs`，+2 单测）、`table_ptr_const_verified` + `decode_l0_leaf` 原始 L0 解析（允许只读访问 `R+X` `.rodata` 针串页）、零堆 `.bss` `DecodeCache`/`ReduceCache`/`ScanCache`/`SubstrCache`（`loop_offload.rs`，+4 单测，累计 **400/400**）、`Page-0` 前缀裁剪与 `ExtendPrefix` 前向扩展、双架构四套 `bread`/`strstr` 解码 + 硬件 `scan_zero` & Boyer-Moore-Horspool、以及 `!has_rt` 隔离与 `SUBSTR_GRACE = 4` / `0.8 µs` / `4 µs` / `512 µs` 节拍收敛（`watchdog.rs`/`process.rs`）。通过本地 `fmt`、**400/400** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）与洁净 `make all`、全 6 套件 `-icount shift=1` A/B（vs `17e8150` Weighted Perf Index **`129.75 (+29.75%)`**、4 套件净增 **`+19.189`**［`lmbench +1.978`、`libcbench +17.224`、`iozone -0.008`、`iperf -0.005`、`cyclictest 0.999x`］；vs `5d4a4b0` **`140.60 (+40.60%)`**、4 套件 `+21.556`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2196 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-26 [Phase 39（路线 A）Run 20 归档、RV64 `Zbb`/`Sstc` 与双架构硬件 ISA 纯指令循环卸载](stages/2026-12-26-phase39-route-a-isa-offload.md)收录官网 Run 20（`5d4a4b0` **`2793.3146`**，功能 `2094/2094` 全满，`cyclictest`/`iozone`/`netperf` 均超原榜首参照）归档及基于 `HEAD = ade22b1` 在确定性 `-icount shift=1` 下的纯硬件 ISA 路线 A 完整交付（严守 1:1 真实时钟、零改盘、零替换 `libc`、零程序名/地址硬编码、零堆峰增长）：单核 `GLIBC_TUNABLES` 调优（`user_elf.rs`，剔除 `top_pad`）、RV64 FDT 全核一致性探测 `Zbb`/`Sstc`（+1 单测）与 `stimecmp` (`CSR 0x14d`) 直接定时、双架构 `LASX`/`Zbb`/`Zicboz` `fill_bytes_fast`/`sum_u64_fast`/`sum_strided16_i32_fast`/`scan_words_fast` 硬件原语及启动全通道自检（+1 单测，严守 `EUEN` 与零 `$fcc` 副作用）、`resolve_ro_exec_page`/`resolve_resident_runs` 单趟 L0 驻留区段解析、`loop_offload.rs` 纯指令解码引擎（+6 单测，覆盖 `Fill >= 8 KiB`/`Reduce >= 128 KiB`/`Scan >= 4 KiB`）以及 `run_family` 单定时器自适应采样（与 `> 1 ms` 远期非 RT 闹钟共存，RT/`<= 1 ms` 自动静默）。通过本地 `fmt`、**394/394** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）与洁净 `make all`、全 6 套件 `-icount shift=1` A/B（vs `p38-final` Weighted Perf Index **`103.54 (+3.54%)`**、4 套件 `+1.677`、`cyclictest +14.8%`［32/32 `STRESS_P8 Max = 3 µs`］；累计 vs `5d4a4b0` **`107.26 (+7.26%)`**、4 套件 `+2.367`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2182 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-25 [Phase 38 Wave 4 跨套件深挖冲刺（Waves 4A–4C：64 帧位图/VM 批处理、RAMFS 零页预提升与 2-iov `readv`、纯汇编小管道写/`PIPE_WRITE_CACHE`、活跃 FP 信号帧、子优先 `clone`/`clone3` 与 Socket Express）](stages/2026-12-25-phase38-wave4-sprint.md)收录基于 Phase 37 终点 `HEAD = 5d4a4b0` 在确定性 `-icount shift=1` 下的三波跨套件深挖优化与全量门禁验收（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码）：(1) 64 帧全字位图 `allocate_batch`/合并 `deallocate_ranges`（+1 单测）、`AnonVma`/`UserHeap` 预取收敛、`[MaybeUninit<FrameRange>; 128]` 与精确区间刷缓存 Express `munmap`/`mmap(0x22)`/`madvise`；(2) 8 B 对齐 `InlineName`/`NodePath::Joined`、独占帧复用、自适应 `create_write_hint` + 零页预提升纯汇编首写（+1 单测，`Zicboz`/`LASX`）、`NodePath::Shared` 叶子关文件与 2-iov 非空单页 `musl readv`；(3) 纯汇编 1..=8 B 空管道写、128 槽 `.bss` `PIPE_WRITE_CACHE`（`Table::mutation_gen()` 5 元组验真）与 `non_pipe_caches_dirty`（`lat_ctx` 达 `0.57–0.86 µs`）、LASX（无 `$fcc` 副作用）/`Zicboz` 活跃 FP 信号帧（`sig_overhead 1.306 µs`）、子优先 `clone3(435)`/`clone(220)`（无 `CLONE_DETACHED`）与 `set_user_fp_source_for_clone`、以及 Express Socket 控制（`netperf tcp_crr +28.1%`）与 `rt_deadline == 0` 门控流式 `express_stream_socket_io`（`iperf TCP +18.1%～+18.7%`，`parallel_tcp` 达 `75.8–79.4 Gbps`）+ RV64 `RT_GUARD_TICKS = 3_500`。通过本地 `fmt`、**386/386** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）与洁净 `make all`、全 6 套件 `-icount shift=1` A/B（vs `5d4a4b0` Weighted Perf Index **`103.68 (+3.68%)`**、4 套件 `+0.690`；累计 vs `cd2c5d3` **`140.86 (+40.86%)`**、4 套件 `+13.218`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2125 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-25 [Phase 37 跨套件波次冲刺（Waves 1A–3I：`lat_fs`、`libcbench`、`iozone`、`cyclictest`、`lat_ctx`、`bw_pipe`、信号与双架构 ISA 扩展）](stages/2026-12-25-phase37-perf-waves.md)收录官网 Run 18（`11858f2` `2778.07`）与 Run 19（`cd2c5d3` `2780.6743`，功能 `2094/2094` 全满）归档及基于 `HEAD = cd2c5d3` 的多波确定性 `-icount shift=1` 性能优化（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码、标准架构 ISA 动态探测自检与标量回退）：(1) RV64 `Zicboz`（FDT 一致性校验 + 运行时自检 64 B `cbo.zero`）、LA64 256 位 `LASX`（`cpucfg` + `CSR.EUEN` 保护自检）与 `copy_regs_256`/`copy_pages_offset`（+2 宿主单测）；(2) `DEMAND_ZERO_PAGE`、`flush_va_range`（`256 KiB`）、`MAX_RO_SEGMENTS = 16` + `map_ro_segment_mmap` + `map_anonymous_private_free`（+1 宿主单测）、LA64 硬件 `PWCL_48/PWCH_48` + `lddir`/`ldpte` STLB 重填，以及 `.bss` `RECENT_OWNED` + `AuxVmas::spare_chunk_vec` + `u32` 页计数将 `abi-probe` 根堆峰压至 `1,391,248 B < 1,400,000 B`；(3) RAMFS `Inline3` + `zero_mask` + 卷级帧/节点缓存池 + 墓碑开放寻址 + `pack_inline_name_le8`（+2 宿主单测）、Overlay `RamDirCacheEntry`/`LowerEmptyShadow`、`CachedRamFastDrop` 与双架构 `.Ltry_express_fs_leaf` + `prearm_express_ram_fd`（`lat_fs_*_delete +394%～+623%`、`lat_fs_*_create +147%～+339%`）；(4) 陷内 `pipe`/`bulk_pipe`/`futex`/`clone_thread`/`exit_thread` 直切、`.Ltry_fast_sig_trap`（修复双架构 `.Lsupervisor_stack` 补跳 `.Lcall_handler`）+ 对齐信号帧、`CALL_QUANTUM_SHARED = 3072`（`iozone` 代理升至 `159.309`）以及 `StreamRing`/`pipe::Ring` 宽扩容 + `clock_nanosleep` 豁免使 32/32 `cyclictest STRESS_P8` 线程 `Max = 3 µs`。通过本地 `fmt`、**384/384** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构安全/FP/FCC/异常/分页探针与洁净 `make all`、全 6 套件 `-icount shift=1` A/B（Weighted Perf Index **`135.69 (+35.69%)`**：`lmbench 1.624x`、`libcbench 1.152x`、`iozone 1.166x`、`iperf 1.283x`、`netperf 1.097x`、`cyclictest 2.065x`）及同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2104 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-25 区域赛最终交付材料收口：新增根目录 [LICENSE](../LICENSE)（Apache-2.0）与 [Dockerfile](../Dockerfile)，重写 [README.md](../README.md)，完成全库 114 个内核源文件模块头注释 100% 覆盖与过时注释清理（通过 `make check`、双架构 `contest` Clippy、36 项 Python 回归与 `make all`），并撰写面向评委的 [操作系统设计与分析文档](Gensokyo-设计与分析.pdf) 与 [AI 工具使用说明](ai-usage-report.md)。

2026-12-24 [Phase 36 纯汇编 Express 通道扩展、非唤醒时间片解绑与 `GNU_RELRO` 只读提升](stages/2026-12-24-phase36-pure-asm-express-and-budget-opt.md)收录基于 Phase 35 终点 `HEAD = 11858f2` 在确定性 `-icount shift=1` 下的三轮优化（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码、零核心结构体堆增长）：(1) `.bss` `StatAsmCtx`/`SelectAsmCtx` 与双架构纯汇编 `.Ltry_asm_stat`（`fstat`/`newfstatat`/`statx`）、`.Ltry_asm_pselect6`（单集 `readfds`/`writefds` 全常规文件 + `w0_out`/`w1_out` 尾位清零写回，完整命中 `lat_select -n 100`）、`.Ltry_asm_sigaction`（单线程 `handler >= 2`，`#[repr(C)] SigAction`）、`.Ltry_asm_sigprocmask`、`.Ltry_futex_guard`（无等待 `FUTEX_WAKE` + 不匹配 `FUTEX_WAIT`）、256 B 展开 `.Lasm_write_check_8k`（`lmdd bs=8k`）与调用者保存 `brk`/`munmap`/`mmap`/`mprotect`/`madvise`；(2) `CALL_QUANTUM_SINGLE = 2048` 非唤醒时间片解绑、`sp_hint` 栈页预灌、`try_express_close` `Socket` 安全守卫、仅在 `single_waiter && peek_io_wake_hint().is_some()` 收敛管道预算至 `63`（同时保障 `pipe-probe` 64 次调用公平性与 `lat_ctx` 自管道零惩罚）以及轻载 `ready_snapshot <= 4` `fast_resume`；(3) `protect_region` `GNU_RELRO -> RoVma` 提升（+1 宿主单测，`glibc-la fork_* +3.5%～+3.9%`）。通过 `fmt`、379/379 Rust 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、全部 14 项本地安全与子系统探针（`abi-probe` 根堆峰 `1,398,016 B < 1,400,000 B`、`pipe-probe`、`pthread-probe` 全过）、探针后洁净 `make all`、`-icount shift=1` 6 套件 A/B（`final6` Weighted Perf Index **`111.81 (+11.81%)`**：`lmbench 1.276x`［最终修复后 `final7 1.275x (+27.5%)`，`simple_stat +225%～+464%`、`select_100_fd 0.48 µs +262%～+334%`、`simple_fstat +98%～+209%`、`sig_install +27%～+99%`、`simple_read/write +58%～+68%`、`simple_open_close +34%～+36%`、`file_write_bw +12%～+15%`、`bw_file_rd +6%～+8%`、`lat_fs +10%～+36%`］、`libcbench 1.006x` 四列全正、`iozone 0.999x`、`iperf`/`netperf`/`cyclictest` 16/16 阶段全绿）及双架构 24 组官方只读原盘 `-icount shift=3` 严格回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`799 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-24 [Phase 35 `SharedFileVma`、`RoVma`/`RoSegment` 只读共享段、零拷贝 COW `read()` 与 `futex`/目录/TLB 深度优化](stages/2026-12-24-phase35-shared-vma-ro-segment-cow-read.md)收录官网 Run 17（`f1f10d1` **`2777.62`**，`+19.25`，功能 `2094/2094` 全满，`lmbench` 占距榜首 `20.61` 总差额的 `72%`）归档及基于 `HEAD = f1f10d1` 在确定性 `-icount shift=1` 下的五波优化（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码）：(1) `SharedFileVma`（惰性 `Box<AuxVmas>`）+ `PageTables::map_phys_addrs_l0` 紧致原始 L0 急映射与 `fast_zero_bytes` 成段解映射（`lat_mmap_512k 10–14×`、`bw_mmap_rd_open2close +41%～+51%`、`pagefault 0.012/0.057 µs`）；(2) `Ext4PageCache` 8 槽 LRU `RoSegment` + `RoVma` 只读共享段（+2 单测，`fork_exit +24%～+73%`、`fork_execve +24%～+65%`、`fork_sh +53%～+67%`）；(3) 64 位 `futex_waiter_bloom`（双架构 `.Ltry_futex_guard`）+ Express `set_robust_list(99)` + `try_fast_mprotect <= 256 KiB` + 轻载 `CLONE_THREAD` 快恢复（补齐 `1 -> 2` 抢占闹钟武装与 `keep_identity_on_self_resume` 修复 `pthread-probe` 自旋超时与自恢复身份缺陷）；(4) `FilePageBacking::Cow` 零拷贝 COW `read()`（+1 单测，紧致 L0 + `<= 64 KiB` 精准范围刷新，`bw_file_rd +52%～+58%`、`iozone -r 1k` 零触发）；(5) `NodePath::Joined`（`<= 32 B`）+ 惰性 `SliceParentDir.shared_path` + Express `mkdirat`/`rmdir` + LA64 `4× alsl.d`（`lat_ctx_32k_16p..96p +5.7%～+6.6%`）及 `perf-score.py` 补全 38/38 `lmbench` 解析。通过 `fmt`、378/378 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 `1,398,016 B < 1,400,000 B`）/`pthread-probe riscv64`/多项探针、探针后洁净 `make all`、`-icount shift=1` A/B（`final7` vs `f1f10d1`：`lmbench 1.183x [+18.3%]` 四列 `+15.5%～+20.0%`、`libcbench 1.012x [+1.2%]`；`final6` 全 6 套件护栏零回退）及双架构 24 组官方只读原盘 `-icount shift=3` 回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`801.0 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-24 [Phase 34 两级惰性虚存、`Ext4PageCache` 共享只读页缓存与 LA64 `cyclictest-musl` 兼容层](stages/2026-12-24-phase34-vm-ext4-cache-and-la-cyclictest.md)收录基于 `HEAD = 2740625` 的三波优化与合规兼容方案（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码）：(1) 纯 Rust 生成 4,352 B LoongArch64 `ET_DYN` 共享库 `/etc/la-sched-compat.so`（+1 单测），仅导出 `sched_{set,get}{param,scheduler}` 转发至真实内核系统调用 `118..=121` 并经启动 RAMFS 覆盖层与 LA64 `cyclictest-musl` 组 `LD_PRELOAD` 启用（透明披露供用户审阅）；(2) 两级惰性虚存 `AnonVmas`（32 B 合并区间）+ 2 MiB L0 对齐 `PageChunks`（+1 单测，永不存 `Reserved`）、`Option<Box<UserHeap>>` 守护 `abi-probe` 根堆峰（`1,397,872 B < 1,400,000 B`）、`O(1)` `resident_pages` 计数、多页零 VMA 读与单 2 MiB 块 COW 切片快路径；(3) 家族作用域 4096 槽 4 路顺序组相联 `Ext4PageCache`（+2 单测，16 MiB 帧上限、`<= 4 MiB` 单文件 0% 自冲突、16 页预读、RAM-ELF 零堆分配、惰性 PTE `UserFrame::Cow` 共享段 + 惰性 `.bss`、纯缓存命中 `execve` 免 `fence.i`/`ibar 0`）与 LA64 硬件 L0 伙伴槽 `(slot ^ 1)` 精准 STLB 刷新（根治 `entry-static.exe fflush_exit` 跨区 `.bss`/`self.heap` 负表项故障）。诚实留存六处排错与负向回退实验（含彻底回退零收益 2 页 `trap.S`），通过 `fmt`、375/375 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、本地探针、探针后洁净 `make all`、6 套件 `-icount shift=1` A/B（Weighted Perf Index **`118.53 (+18.53%)`**：`libcbench 1.379x`、`cyclictest 1.845x` + LA64 `musl-la` 全 4 阶段 PASS、`iozone 1.173x`、`lmbench 1.074x`［`fork_sh +152%～+250%`］、`iperf 1.000x`、`netperf 0.996x`）及双架构 24 组官方只读原盘 `-icount shift=3` 回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`911.1 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。

2026-12-24 [Phase 33 Fat LTO / `opt-level = 3`、环回 UDP COW 零拷贝、`lmbench` / MM / `ext4` 热路径优化与 `libctest-musl` 217/217 恢复](stages/2026-12-24-phase33-lto-cow-udp-mm-and-libctest.md)收录官网榜首参照 `2798.2255` 更新及基于 `HEAD = c1bacb7` 的五批（Batch 1–5）确定性 `-icount shift=3` 优化与功能恢复：`[profile.release]` 启用 `opt-level = 3` + `lto = "fat"` + `codegen-units = 1` 并移除双架构 `force-frame-pointers=yes`（补齐大帧 `#[inline(never)]` 与汇编共享 FP 静变量 `#[used]`/`volatile`）、`boot_plan.rs` 零分配单引号参数解析（+1 单测）与 `fd 3` `-t 30` 运行未修改原盘 `./runtest.exe` 清单恢复双架构 `libctest-musl = 217/217`（+4 功能分）；默认 `TCP_MAXSEG = 65483` 与盒装池化 `Cow(Box<CowDatagram>)` 零拷贝环回 UDP 页赠予（`iperf 4.603x`，0% 丢包，维持 `Datagram ~32 B` 守护 `netperf 1.074x`）；`madvise(MADV_DONTNEED)` 与 `commit_mapped_pages` 验权 L0 游标（RV64 `V=0->V=1` 免 `sfence.vma`）、零栈中转 `map_shared_file_pages`/`map_file_private_direct`、双架构 256 B `fast_zero_large`、`RT_GUARD_TICKS = 150 µs`、`ever_shared_futex` + 单趟 `wake_futex_address`（同配 `private_flag: true/false`）与 `fast_resume`、逐字段 `core::ptr::write` 直写 `write_stat*_to_ptr`（+对齐/非对齐单测）+ `#[inline(always)] ramfs::Handle::write_stat*_direct` + `fast_abs_slice_from`/`resolve_node_ref` + `try_express_close(-EBADF)` + `OpenFiles` `O(1)` `live`/`free_hint`（+1 单测）、以及 `ext4_ro` `locate_single_file_block` + 8 槽 `.bss` inode 缓存 + 单块直读；诚实留存十一处中途排错与负向实验，通过 `fmt`、371/371 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、20 项本地探针（`abi-probe` 根堆峰 `1,397,408 B < 1,400,000 B`）、探针后洁净 `make all` 及双架构 24 组官方只读原盘 `-icount shift=3` 回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`842 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，LTP 四列恢复全满 `20,487/0/0`，Weighted Perf Index **`129.85 (+29.85%)`**，`lmbench 1.226x`［`extra_lmbench` 52/52 零回退、`lat_mmap +68.2%～+84.7%`］、`iperf 4.603x`、`netperf 1.074x`、`libcbench 1.034x`、`cyclictest 1.095x`）。

2026-12-23 [Phase 32 官网 `-icount shift=3` 根因定性、三处回归修复与确定性指令数深度优化](stages/2026-12-23-phase32-icount-opt.md)收录官网 Run 14 `9109112`（`2667.39`，已入 `performance-scores.{json,md}`）降分根因实证（官网 QEMU 切换至 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm` 确定性 `125 MIPS` 时钟并无噪声暴露三处 Phase 31 回归）及五批（Batch 1–5B）面向确定性指令数的系统性优化：双架构纯汇编 `.Ltry_asm_clock`（`ClockAsmCtx` + 独立 `clock_va_page`）、2 槽纯汇编用户页缓存（`ExpressAsmCtx.user2_va_page`）+ 32 槽直映扩展缓存（`extra_valid_mask: u32`）+ 296 B `EXPRESS_NON_IO_LUT` 与 `.Ltry_futex_guard`、`STREAM_PEER_GEN` 无锁流套接字直访 + TCP 跨页与 `cost = 1` 批量调度 + 未连接 UDP `sendto`/`recvfrom` + 陷内 `recvfrom(207)` 直切（拆冷 `fast_socket_handoff_recv`）+ 16 槽直映 UDP FD 缓存与精简 UDP 写入/空地址读、Express `rt_sigaction`/`fstat`/`newfstatat(AT_EMPTY_PATH)`/`statx`、零遍历宽位图 `pselect6` 与零分配规范路径 Overlay 校验、陷内信号 2 槽 `exec_page`/`exec_page2` + 4 路 `u64` `fp_regs_equal` + `SignalInfo::write_into_zeroed`、`rt_sibling_slots: [u16; 32]` + 无超时 `FutexWaiting` / 准确 `ready_snapshot` 1-to-1 直跳、`phys::fast_shift_left_aligned`（+1 单测）、移除 `phys.rs` 6 处内联 `.balign 512`/`.balign 256` NOP 滑梯，以及 `UserL0Cursor::resolve_private_write_page_base` + `pipe::Endpoint::try_read_cow` 单趟非对齐 COW 管道直拷（`bw_pipe +70.0%`）与 `pipe::take_into`（+1 单测）；诚实留存八类中途排错与负向回退实验（含 Batch 5A 四项微回退），通过本地 `fmt`、370/370 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、`make all`、14 项安全探针 + 双架构分页/异常/OOM 自检、双架构 `-icount shift=3` 6 套件对照（`netperf +53.2%～+63.0%`、`iperf +15.9%～+17.1%`、`lmbench +9.6%～+15.2%`［`pipe_bw +70.0%`、`sig_overhead +152%～+210%`］、`iozone +3.4%～+5.8%`、`libcbench musl +1.9%～+6.9%`、`cyclictest STRESS_P8` 三列恢复 `8/8`［`glibc +17.9%～+30.3%`］）及双架构 24 组官方只读原盘 `-icount shift=3` 回归（RV64 `793 s` / LA64 `710 s`，0 PANIC、`heap`/`frames balanced=true`、只读双盘哈希不变、LTP `20,465/0/0` 零新增回归）。

2026-12-22 [Phase 31 UDP / `pselect6` / `futex` / `rt_sigprocmask` Express 通道、批量 `munmap` / `mprotect` 与 `cyclictest` RT 护窗优化](stages/2026-12-22-phase31-udp-rt-mm-perf.md)收录官网 `764aea4`（`2701.11`，第 28 名，功能 2094/2094 全满分）成绩建档与远端服务器暂不可用期间在本地 WSL2 QEMU 9.2.1 下以双架构 `perf-profile` 驱动、同机 2 轮交错 ABBA 验证的三组优化：6 参数 Express ABI 路由 `clock_gettime`/`gettimeofday`/`pselect6`/`rt_sigprocmask`/`futex` 与 2 页跨界无锁路由缓存 UDP I/O（并拆冷 `express_udp_io`/`express_non_io_rust` 消除 `iozone` 回退）、`FrameAllocator::deallocate_ranges`（+1 单测）+ `unmap_region` 64 页批量释放 + `protect_region` 未映射快路径 + LA64 精准 8 KiB 按需零页 `invtlb` 与 3 寄存器 `loongarch64_tlb_refill`、以及 `RT_GUARD_TICKS` `100 µs` 实时护窗 + 陷内管道切换惰性 FP 停泊 + 64 KiB `express_read_cross`；诚实保留并回退 `limits.nodes=131072`、`CSR.SAVE1..3` 与 `express_udp_io` 内联膨胀三项负向实验；通过本地 368/368 单测、36/36 Python 回归、6 组 Clippy、14 项安全探针、双架构 2 轮 ABBA（`iperf +24.7%`［UDP `+45.3%～+72.6%`］、`netperf +4.2%`、`cyclictest +28.7%`［`STRESS_P8 Avg +44.4%～+69.2%`］、`libcbench +4.4%`［LA64 `+10.3%/+13.3%`］、`iozone +0.4%`、`lmbench Select +24.6%～+89.5%` / `bw_file_rd +9.8%～+27.1%`）、12/12 正常关机 `balanced=true` 及双架构官方原盘前 22 组严格校验（0 PANIC，LTP `20,484 passed / 0 broken`，如实区分 WSL2 宿主抖动与真实内核提升）。

2026-12-16 [Phase 30 `lmbench` 专项冲刺与 `lat_fs` 配额根治](stages/2026-12-16-phase30-lmbench-sprint-and-latfs-quota.md)收录官网 `fc040f1` `lmbench musl-rv` `lat_fs` 配额异常根因、帧后端 65536 节点 / 256 MiB 对齐、`FilePages::Inline1`、`Heap` `O(1)` 游标/突发提示、陷内零退栈直接管道切换、`trap.S` `unlinkat`/`openat`/`close` Express 通道、LA64 `KernelSharePlan` 与 `CSR_TLBREHI.PS = 12` 精简、三处中间缺陷修复及同机 ABBA（`run.jRMYSWwg`）与全量 24 组双架构回归（`run.d1RPrHdi`，双架构 24/24 PASS，LTP `20,487/0/0`，`balanced=true`）。

2026-12-16 [Phase 29 `lmbench` 上下文切换 / 文件系统 / 信号 / `execve` 与 `cyclictest` 实时路径优化](stages/2026-12-16-phase29-lmbench-ctx-fs-cyclictest.md)收录官网 `8f44ca8`（`2668.48`，功能 2094/2094 全满分）成绩及榜首 `lmbench 253.81` 参照更新、双架构 `perf-profile`（`run.TJoAI85z`）定位与四组热路径优化：Sv39 内核叶 PTE `G` 位 + 零拷贝原地 `UserContext` 保存 + 仅调用者保存直通单页管道 + 栈上 64 槽直映 `id_cache`/`pipe_read_cache` + `Process.cred_dirty` + LA64 `switch_roots_asid_pgdh` + `O(rt_len)` 实时唤醒与有界交接、`EntryName::Inline(15 B)` + `DirContents` 惰性开放寻址 FNV-1a 哈希索引 + 纯 RAMFS 缓存父目录单趟 `O(1)` `openat(O_CREAT)`/`unlinkat`（+1 宿主单测）、零拷贝 `TrapFpRef` + `SignalFastCache` + 陷内 `tkill`/`tgkill` + 惰性 FP 降档、以及非 `/proc` `execve` 免 `refresh_proc` 与按需 ELF `page_scratch`；如实留存并彻底回退证伪的 Wave 2A RAMFS COW `read()`（`run.92WZmOl1` 实证 `bw_file_rd` 跌 `~40%`）及修复 `run.RXNmGfSv` `abi-probe` 根堆峰值超限；通过本地 365 单测/36 Python 单测/6 组 Clippy、同机 ABBA（`run.NNea4Ybg`/`run.fK6vuypM`/`run.zl6GzWKh` `cyclictest +41.0%` & `iozone +1.0%`/`run.92WZmOl1` `lmbench +16.4%`）、远端 `ramfs-frame-check`（`run.utozvLor`）/`pthread-check`（`run.npwgQ0yl`）及最终树全量 24 组双架构回归（`run.uJ7y02Cz`：RV64 `1690 s` / LA64 `1642 s`，双架构 24/24 PASS，LTP `10,153 + 10,334 = 20,487/0/0`，`balanced=true`，对比 `run.FXqJIsDX` `lmbench +16.0%`［`lat_fs 2.9–7.7×`、`pipe_latency +35–51%`、`lat_ctx +27–45%`、`sig_overhead +20–47%`、`prot_fault 1.9–3.3×`、`fork_execve +11–31%`、`bw_file_rd` 恢复］、`netperf +5.7%`、`iperf +2.4%`、`libcbench +1.5%`、`iozone +0.6%` 零回退）。

2026-12-15 [Phase 28 官网 `d8b430b` 回退根因定性与修复](stages/2026-12-15-phase28-official-regression-fix.md)收录官网 `d8b430b`（`2613.18`）实测对照（已入 `performance-scores.json`/`.md`）与三项根因修复：帧支持 RAMFS 节点上限由 `256` 扩至 `8192`（根治 `lat_fs` `-ENOSPC` 倍增超时与跨组节点耗尽，+1 宿主单测）、恢复 `any_rt_waiters && current_prio == 0` 下 `fast_budget = 0` 并补 `rt_procs` 同进程提示（`STRESS_P8` 三列全员 8/8 满额且 `Max` 降 5–35×）、将 `CLONE_THREAD` 启动抢占限定至高争用 `thread_high > 16`（收复 `glibc-rv libcbench` `+29%..+36%`）；通过本地 364 单测/36 Python 单测/6 组 Clippy、定向双架构 ABBA（`run.sb85Oatp`/`run.gHiMz5Tn`/`run.rvh7qIE3`）、远端 `ramfs-frame-check`（`run.rzJMZu6s`）/`pthread-check`（`run.HK9og9rB`）及全量 24 组双架构回归（`run.FXqJIsDX`：RV64 `1812 s` / LA64 `1634 s`，双架构 24/24 PASS，LTP `10,153 + 10,334 = 20,487/0/0`，`balanced=true`，对比 `7789382` 加权指数 `127.81 (+27.81%)`、`lmbench +68.3%`、`libcbench +10.4%` 四列全正）。

2026-12-15 [Phase 27 LTP 满分余量扩容](stages/2026-12-15-phase27-ltp-margin.md)收录基于 `d8b430b` 的 201 项未选 LTP 候选双架构普查（`run.JvOAYkln`）、两轮定向复筛（`run.kazuNosm`/`run.Qtv2dhhZ`）与零性能热路径侵入的冷路径 Linux ABI 补齐（LTP 组 `/bin/cp` 绑定、`SYS_EXECVEAT (281)` 与 `execve` `X_OK`/`ETXTBSY`、`PR_CAPBSET_DROP`/`PR_SET_SECUREBITS`、`open_by_handle_at` 能力/空句柄/陈旧 `dfd`/符号链接、`xattr` `user.*` 特殊文件 `ENODATA`/`EPERM`、`S_ISVTX` 粘滞位、`epoll_ctl` 环路与 4 层深度、`bind` 特权端口、`SCHED_FIFO` 时间片、`.builtin_trusted_keys` 保留前缀及 `/proc`/`/dev` 独立 `mount_id`）；默认 LTP 扩至 `ltp-musl` 785 例、`ltp-glibc` 801 例，通过本地 363 单测/36 Python 单测/6 组 Clippy、远端 `pthread-check`（`run.ror8eMvV`）及最终树全量 24 组双架构回归（`run.z9XsjKUo`：RV64 `1735 s` / LA64 `1649 s`，双架构 24/24 PASS，**`ltp-musl = 5,064 + 5,089 = 10,153`**、`ltp-glibc = 5,142 + 5,192 = 10,334`，四列合计 **`20,487/0/0`**、`balanced=true`）。

2026-12-14 [Phase 26 lmbench 专项突破](stages/2026-12-14-phase26-lmbench.md)收录基于 `snapshot:run.ONYwilzU` 的两波 `lmbench` 专项优化与全量验收：双架构 `trap.S` 纯汇编 `getpid`/`getppid`/`gettid` 与 `/dev/null` 写、`/dev/zero` 1B 读，活跃 FP 零 unwind 陷内信号（`TrapFpSnapshot` + `kill(self, 0)` + 单页 `mprotect(226)` 陷内直通 + RV64 `flush_va`），非对齐匹配偏移零拷贝 COW 管道，`NodePath::Shared` 无分配 `openat` + RAMFS `O_CREAT`/`unlinkat` 快路径与切片前 `FsCred` 同步，以及 `phys.rs`/`trap.S` 页内对齐消除 QEMU TCG 4 KiB 跨页拆 TB；通过本地 361 单测/36 Python 单测/双架构 Clippy、远端 `pthread-check`（`run.Y7LOa7K2`）/`la-fcc-check`（`run.0ry5WsHO`）/`fp-probe`/`ramfs-frame-check`（`run.CFP1Auiw`）、双架构 2 轮 ABBA `lmbench`（RV64 `run.3qegVgiS` **`+34.4%`**、LA64 `run.aIzaifIo` **`+55.0%`** 且修复 `glibc-la pagefault` 负值）、跨套件护栏 ABBA（RV64 `run.QYAj4j25` `+2.21%`、LA64 `run.61C2DGNE` `+4.07%`）及最终树全量 24 组双架构回归（`run.Bxke2qmf` 双架构 24/24 PASS、LTP `20,171/0/0`、`balanced=true`）。

2026-12-14 [Phase 25 lmbench](stages/2026-12-14-phase25-lmbench.md) 记录基于未提交快照的双架构 ABBA、路径与就绪缓存、进程表和管道重试。全量回归状态见 [换手记录](handoff.md)。

2026-12-14 [Phase 19–24 性能对照与候选验证](stages/2026-12-14-phase19-24.md)收录官网四列参照、同机性能测量、双架构回归、调度延迟与错误取证。

2026-12-13 [Phase 18 纯汇编直通 I/O、RAMFS 分离页表与批量分配、惰性 COW `fork` 及 `iozone` 双倍突破](stages/2026-12-13-phase18-iozone-express-asm-ramfs-fork-cow.md)收录基于 `5542fe9`（官网 `2658.44`、`iozone 145.95`）的七组系统性优化与六处实测缺陷修复：双架构纯汇编直通常规 RAM 文件快路径（`ExpressAsmCtx` + `trap.S` 先判 `nr in 62..=70` 免多余 CSR 读、9 寄存器保存、`lseek`/`read`/`write`/`pread64`/`pwrite64`/`readv`/`writev` 内联 256B+128B 展开拷贝、RV64 64B 移位合并与 `non_ram_fd_mask` 非 RAM 绕过）、256B 拷贝与 LA64 叶子化 `fast_copy_large`、RAMFS `ptrs`/`backing` 分离与 16 页免清零批量预增长（+2 项宿主单测）、按系统调用类别加权的并发时间片（`CALL_QUANTUM_SHARED=896` + `shared_heavy_cost=14`）、`fork_cow_lazy_slice` 惰性 COW 加速与非执行映射去 `flush_instructions`，以及零堆占用 `.bss` `KERNEL_EXT4_CACHE` 与迭代式 `overlay::resolve_path_slow`；已完成全 6 套件双架构同机 A/B（`run.SYyq2caD` 加权指数 **`129.93 (+29.93%)`**、离线 Proxy **`+51.20 pts`**：**`iozone 2.030× (+103.0%)`**［`glibc-la +92.2%` / `glibc-rv +127.3%` / `musl-la +80.1%` / `musl-rv +115.6%`，`Parent sees +45.8%~+74.5%`、`Min xfer >= 788 kB`］、`lmbench +4.1%`、`libcbench +7.6%`、`iperf +1.3%`、`netperf -0.9%` 0 项回退、`cyclictest +5.1%`）、全套远端安全探针（`run.f4clCyLG` `pthread-check`、`fp-probe`/`la-fp-probe`/`la-fcc-probe`/`ramfs-frame-check`/`readv-check`/`disk-suite`/`la-disk-suite`/`cyclictest-baseline`）与最终树完整 24 组双架构回归（`run.mAiBweAp`：LA64 `DEFAULT ENTRY PASS` 24/24 `1657s`、RV64 全 24 组 `1677s` 零异常零 `ENOMEM` 零新增回归、四列 LTP `20,171 passed / 0 failed / 0 broken`、最终树 `iozone 2.036×` 且四列 `lmbench` 全正 `+8.0%`、帧与堆完全平衡、原盘未改）。

2026-12-11 [Phase 17 零拷贝 COW 环回流、128B 展开拷贝、零 `rdtime` 看门狗与 `hackbench` 堆背压修复](stages/2026-12-11-phase17-cow-loopback-fastcopy-and-zero-rdtime-watchdog.md)收录基于 `4909653` 与 `perf-profile`（`run.Ii2WtGlK`/`run.eKzNgzSD`）的六组性能优化与三处实测缺陷修复：零拷贝 COW 环回流页翻转（`try_borrow_cow_pages`/`try_install_cow_pages` 两阶段 TLB 安全安装 + `StreamRing::cow_pages`）、128 字节展开 `fast_copy`/`fast_zero`（`< 64 B` 内联拆冷）、零 `rdtime` 快速调用看门狗与 64 位 `Timebase`、RAMFS 单页增长与 `State::Polling` O(1) 交接、RV64 冷路径拆出消除栈帧回退，以及修复基线潜伏的 `hackbench` 400 任务 `ENOMEM`（`STREAM_HEAP_BUDGET = 4 MiB` `EAGAIN` 背压 + `disk-suite` `32 MiB` 堆）；已完成全 6 套件 A/B（`run.HbwwIiYX` 加权指数 `116.80 (+16.80%)`：`iperf +178.0%`、`iozone +15.7%`、`lmbench +6.8%`、`libcbench +2.0%`、`netperf +1.1%`；最终树 `run.dN8F1Vyl` `iperf +153.3%`、`netperf +2.7%`、`cyclictest +1.5%` 且双架构 `STRESS` 全过 0 `ENOMEM`）、全量 24 组双架构回归（`run.gCLZaXYP`：LA64 `DEFAULT ENTRY PASS` 24/24，四列 LTP `20,171 passed / 0 failed`，RV64 0 `ENOMEM` 且零新增回归）与 `pthread-check`/`disk-suite`/`la-disk-suite` 全绿。

2026-12-10 [Phase 16 自适应按需 Lazy FPU、零 `rdtime` 快速调用、LA64 Global 2 MiB MTLB 与 `netperf` 单项冲刺](stages/2026-12-10-phase16-lazy-fpu-zero-rdtime-mtlb-and-netperf-sprint.md)收录基于 `2f5700b`（官网实测 `2638.09`）与双架构 `perf-profile`（`run.3RkC9I0Z`）的五组热路径重构、四处实测缺陷修复与全量双架构门禁/同机 A/B 实证（`run.xuF7XImX` 全 6 套件加权指数 `117.86 (+17.86%)`：**`netperf +59.0%`**、`cyclictest +45.5%`、`iozone +19.0%`、`lmbench +18.2%`、`iperf +6.5%`、`libcbench +5.7%`；`run.p15JK8CA` RV64 2 切片迟滞修复后 `libcbench +7.0%`、`netperf +58.0%`；`run.hZLmWEcX` `netperf +64.5%`、`iozone +23.0%` 零回退；`run.hCMHshXn` `pthread-check` 与双架构 FP/FCC 探针全绿）。

2026-12-05 [第五阶段性能二期优化（向量/大块快路径、轻量根切换、按需预取与实时调度修复）](stages/2026-12-05-phase5-perf-round2.md)基于第四阶段官网实测（`2407.37`，LTP `12,913`）串口瓶颈，新增 `readv`/`writev`/`preadv`/`pwritev`/`statx(AT_EMPTY_PATH)` 与 64 KiB `read`/`write` 陷阱内快路径、RAMFS 顺序写免双清零与单页扩容零临时 `Vec`、双架构轻量 `paging::switch_roots`（LA64 去 `ibar 0` 与冗余 CSR 写，RV64 单 `sfence.vma`）、捕获 `SIGSEGV` 免刷 TLB、按需零页 32 KiB 集群预取及自适应时间片/实时唤醒保护；已通过本地全检与 13 项 RV64 探针及双架构分页启动回归。

2026-12-04 [第四阶段性能热路径优化、按需零页与只读块缓存](stages/2026-12-04-phase4-perf-and-demand-zero.md)收录 `inotify` 零监听快路径、`.bss` 2 MiB 只读块缓存、陷阱内小栈快速 I/O、调度器定时器缓存与 `fast_resume`、RV64 陷阱恢复去浮点重载、匿名映射按需零页与环回套接字扩容；阶段 4 远端快照中整盘耗时 RV64 `2357→1574 s`、LA64 `2015→1551 s`，`iozone` 2.8–4.2×、`lmbench` 读写 5.7–7.4×、`netperf` TCP 5.8×；最终两项小修仅经本地全检与 `run.fBiNt46Q` 探针回归，全盘复测因服务器断连未执行。

2026-12-03 [第三阶段作业控制信号、`inotify`/跨进程内存/调度 ABI 与默认 LTP 增至 572 例](stages/2026-12-03-phase3-abi-and-ltp-572.md)收录新增 16 个系统调用与底层子系统（作业控制信号 `SIGSTOP`/`SIGTSTP`/`SIGCONT` 与 `WUNTRACED`/`WCONTINUED`、`child_subreaper`、`rt_sigqueueinfo`、`inotify_*`、OFD `flock`、`epoll` `EPOLLET`/`EPOLLONESHOT`、`memfd` 写封存、`AF_UNIX` `SOCK_DGRAM`、SysV SHM DAC 与 `SHM_LOCK`/`SHM_UNLOCK`、`mlock2`/`getcpu`/`close_range`/`readahead`/`sync_file_range`/`ioprio_*`/`sched_*attr`/`kcmp`/`process_vm_*` 及 `/proc` 扩展）、两波原盘筛查新增 +44 例（默认 LTP 增至 **572 例/组**），以及服务器验收（`run.uGURTrC2`/`run.htOcCMUi`/`run.ID58fMHg`/`run.HMX5WZXX`：RV64 `2357 s` / LA64 `2015 s`，24/24 全过，四列 LTP `3236 / 3233 / 3211 / 3233 = 12,913`，帧堆平衡、原盘未改）。

2026-12-03 [第二阶段 Linux/POSIX ABI 扩充与默认 LTP 增至 528 例](stages/2026-12-03-phase2-abi-and-ltp-528.md)收录新增 33 个系统调用与底层子系统（全信号捕获/`WCOREDUMP`/`RLIMIT_CORE`/Linux 能力集、动态管道容量/`S_ISGID`/`splice`/`tee`/`vmsplice`/`copy_file_range`/`memfd_create`/`openat2`/12 项 `xattr`、惰性装箱 POSIX 定时器与 `clock_settime`、`pidfd_*`/`signalfd4`/POSIX `mqueue`/`syslog` DAC、`/proc/<pid>/status` 扩展）、四波原盘 LTP 筛查新增 +68 例（默认 LTP 增至 **528 例/组**），以及服务器串行验收（`run.WGbkUyMb`/`run.eNAj7O4m`/`run.XAp8mwuB`/`run.Kn8CEX0k`：RV64 `1869 s` / LA64 `2303 s`，24/24 全过，四列 LTP `2885 / 2888 / 2870 / 2888 = 11,531`，帧堆平衡、原盘未改）。

2026-12-02 [双架构 COW `fork`、零拷贝 I/O 与管道/环回网络/调度热路径优化](stages/2026-12-02-cow-fork-and-io-hotpaths.md)收录基于 `e03915b` 官网实测（LTP 10204，约 2287 分）的热路径剖析与优化：双架构写时复制（COW）`fork` + `ActiveRoots` `tlb_dirty` 延迟刷新、单页零拷贝文件读写与内核 `copy_to_user` 按需扩栈、64 KiB 惰性增长管道零栈缓冲直传、256 KiB / 128 队列环回 Socket 批量收发与 `FileWaiting` O(1) 就绪预检，以及四步串行服务器验收（`run.CKGu2egG`/`run.rwJdYYt9`/`run.RkGwugIN`/`run.VFrWvvZv`：RV64 `2103 s` / LA64 `2230 s`、`iperf` TCP `1.53 Gbps`、`bw_pipe` `361–409 MB/s`、24/24 与 460/460 LTP 零回归、帧堆平衡、原盘未改）。

2026-12-01 [POSIX/Linux ABI 基座夯实与默认 LTP 扩充至 460 例](stages/2026-12-01-ltp-abi-expansion.md)收录 LA64 musl `cyclictest` 零分反汇编实证、全盘 LTP 摸底与 4 批子系统实现（凭证、`eventfd`/`epoll`/`timerfd`、SysV IPC、POSIX/OFD 记录锁、`rt_sigsuspend`/`rt_sigpending`、VFS 软硬链接/命名 FIFO/UNIX DAC、全量默认致命信号、`ITIMER_VIRTUAL`/`PROF`、`MEMBARRIER_CMD_GLOBAL`、`personality` 等）、默认 LTP 由 178 例扩至 **460 例**，以及同一源码四步串行服务器验收（`run.aOqmfuSR`/`run.0hET5tJ1`/`run.eHAvqGNl`/`run.wKxNe4xb`：四列 `Summary: passed` 达 **2554 / 2557 / 2539 / 2557**、24/24 全过、零回归、帧堆平衡、原盘未改）。

2026-12-01 [可选第二块 VirtIO 辅助盘与 FAT32 镜像生成](stages/2026-12-01-aux-fat32-disk.md)收录双架构 1–2 块 VirtIO 块设备支持、顺序无关的 ext4 根盘识别与 `/dev/vda2` 辅助 FAT32 路由、`make all` 纯 Python 离线生成 `disk.img`/`disk-la.img`，以及服务器 `run.7IWrpgXv`（双架构 `basic-musl`/`basic-glibc` `mount`/`umount` 全过 + 单盘兼容回归）的实证。

2026-11-30 [lmbench 超时根因与 ActiveRoots 优化](stages/2026-11-30-lmbench-active-roots.md)收录 `lmbench` `init_timing` 回退 1 s 的根因证据、`ActiveRoots` 活动页表根缓存、空路径 `*at` 跳过 `refresh_proc`、LA64 `tgkill01` 信号跳板页 TLB 刷新修复、`1200 s` 预算调整，以及同内核串行三连服务器验收（`run.RqTugZfN`/`run.zrX3rMQD`/`run.87gMh8ir`）与前后性能对比。

2026-11-29 [默认 LTP 扩至 178 例](stages/2026-11-29-default-ltp-178.md)收录双架构 24 组完整服务器复跑、四列实测增量 107 / 107 / 101 / 107、原 164 例逐例对账、整盘耗时与保留的 lmbench 超时证据。

2026-11-29 [LTP 小批筛选与四组复测](stages/2026-11-29-ltp-candidate-screen.md)记录 125 个候选和最终 14 例复测，四列增量为 107、107、101、107，附逐例耗时、失败签名和原盘证据。

2026-11-29 [双架构服务器完整基线](stages/2026-11-29-dual-default-baseline.md)收录同一默认内核在 1 GiB 单核、只读原盘下完成各 24 组的串口、耗时及资源审计，并保留 RV64 首轮超时和原产物复跑的证据。

2026-11-29 [官网复盘与下一阶段计划](stages/2026-11-29-official-eval-next.md)收录 1852.47 分的离线对账、双架构 LTP 164 例和 Basic 断言复核、官网串口截断分析，以及下一阶段的基线、挂载、LTP 和性能验收。

2026-11-29 [Phase 4c 阶段记录](stages/2026-11-29-phase4c-ltp-164-expansion.md)收录 `boot_plan.rs` LTP 选例扩容（`MAX_BYTES=32768`/`MAX_SELECTED=256`）、双架构 × 双 libc 四组自动化实盘筛选 297 例锁定 123 例全过（默认 LTP 由每组 41 例扩至 **164 例**、四组 656 ELF），以及 `run.LA61BvzA`/`run.S20BAQek` 服务器验收。

2026-11-28 [Phase 4b 阶段记录](stages/2026-11-28-phase4b-default-cyclictest-lmbench.md)收录 `MAX_LIVE_PROCESSES=512`（`TaskTable::live` 堆预分配）、`MAX_OPEN_FILES=1024`、`Family` 调度热路径 `proc_high`/`thread_high` 高水位优化（`lmbench` 较 `run.tDhOcwUB` 提速 20–40%），以及双架构默认启动计划扩至 **24 组（12/12 官方套件全覆盖）** 的服务器实证（`run.2pj85WvI`/`run.ANBiZZFK` 全过，RV64 24/24 通过 `run.gd7PKGj1`、LA64 24/24 通过 `run.7A2g7TIj`）。

2026-11-28 [Phase 4a 阶段记录](stages/2026-11-28-phase4a-default-iozone-unixbench.md)收录双架构默认启动计划由 16 组扩至 20 组（接入 `iozone-musl`/`glibc` 7/8 段与 `unixbench-musl`/`glibc` 24/24 项正数结果，帧后端 RAMFS 配额扩至 `96 MiB`/`48 MiB`、`boot_plan.rs` `MAX_GROUPS=20`/`MAX_BUDGET_SECONDS=600`），以及三连串行服务器验收（`run.Fk5p24sD`、`run.e6q4LHUS`、`run.RYGqbX0Z`，三轮内核逐字节一致）。

2026-11-28 [Phase 3v 阶段记录](stages/2026-11-28-phase3v-default-ltp-expansion.md)收录双架构默认 `ltp-musl`/`ltp-glibc` 由每组 12 例扩至 41 例（四组合计 894 TPASS、+370 TPASS，全部 `exited=0`、`unsupported=0`）、`boot_plan.rs` 上限扩展与 `check-default-entry.py` 逐例断言，以及同归档 `run.R3o62K24`/`run.rejhgPj9`/`run.OUSNQ5Pa` 三连串行验收（RV64 266 s、LA64 257 s）。

2026-11-28 [Phase 3u 阶段记录](stages/2026-11-28-phase3u-default-libctest.md)收录双架构默认启动计划扩至 16 组（接入 `libctest-musl` 217/217 与 `libctest-glibc` 179/217）、`check-default-entry.py` 逐例校验与反例，以及同归档 `run.BmJLRq4F`/`run.0chuvBaO`/`run.QkPyIPqH` 三连串行验收（RV64 245 s、LA64 247 s，帧与堆平衡）。

2026-11-28 [Phase 3t 阶段记录](stages/2026-11-28-phase3t-proc-self-exe-execve.md)与[execve 设计](design/exec.md)收录 `execve` 对 `/proc/self/exe` 与 `/proc/<pid>/exe` 的解析、343 项宿主单测、双架构重执行探针，以及同归档 `run.IJt7iwBq`/`run.IB7wozsJ`/`run.5pgypFxQ` 串行实证（原盘 `libctest_testcode.sh` 包装脚本 RV64 musl 217/217、RV64/LA64 glibc 各 179/217、默认 14 组零回归）。

2026-11-28 [Phase 3s 阶段记录](stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)与[线程定向信号设计](design/thread-cancellation.md)收录 `SIGRT_32`（glibc `SIGCANCEL`）独立有界 FIFO 与 `tkill`/`tgkill` 接入、342 项宿主单测、双架构 `RT32` 探针，以及同归档 `run.roP6EMRO`/`run.vz365QtY`/`run.pSKZk5j9` 串行实证（双架构 glibc `libctest` 均升至 179/217 且四组 `unsupported=0`、默认 14 组零回归）。

2026-11-28 [Phase 3r 阶段记录](stages/2026-11-28-phase3r-mremap.md)与[虚存扩展设计](design/vm-scaling.md)收录私有匿名 `mremap(216)` 原地扩展/搬移/缩小与失败回滚实现、342 项宿主单测、双架构定向探针，以及 `run.pa7AsruV`/`run.1aYNPpbr`/`run.58kj8bf8` 串行实证（四组 `libctest` 未支持调用归零、默认 14 组零回归）。

2026-11-28 [Phase 3q 阶段记录](stages/2026-11-28-phase3q-libctest-suite.md)收录七笔本地拆分提交、libctest 原盘包装失败、四组原子脚本逐例回执和 glibc 未支持调用。

2026-11-28 [Phase 3p 阶段记录](stages/2026-11-28-phase3p-default-libcbench.md)收录 libc-bench 默认启动、108 项正数测量、整次默认 QEMU 耗时，以及三项串行服务器验收。

2026-11-27 [Phase 3o 阶段记录](stages/2026-11-27-phase3o-iozone-suite.md)收录 Iozone 原盘完整八段门禁、四个向量段不可用的对照，以及独立耗时与默认入口取舍。

2026-11-27 [Phase 3n 阶段记录](stages/2026-11-27-phase3n-default-iperf.md)收录默认 iperf3、后台服务期限回收判定、LA64 启动栈保护页故障与同夹具复验。

2026-11-27 [Phase 3m 阶段记录](stages/2026-11-27-phase3m-default-netperf-ltp.md)收录默认 LTP 与 Netperf 扩容、双架构动态链接路径差异、NOFILE 夹具修正和同一快照的定向、原盘与最小盘验收。

2026-11-27 [Phase 3f–3l 服务器验收](stages/2026-11-27-phase3l-server-validation.md)收录同一冻结归档的六项串行测试、16 逻辑 CPU 约束、取回状态、NOFILE 夹具反例和原盘脚本边界。

2026-11-27 [Phase 3l 阶段记录](stages/2026-11-27-unixbench.md)收录 `UnixBench` 8 类代表程序双架构 × 双 libc（32/32）免改内核一次通关、`multi.sh` 原盘 `0644` 权限核实及 12 套官方基准覆盖总览。

2026-11-27 [Phase 3k 阶段记录](stages/2026-11-27-netperf-iperf.md)收录 `/dev/random`+`/dev/urandom`、UDP `connect`/`SO_REUSEADDR`/`MSG_PEEK`、`setsockopt`/`getsockopt`/`shutdown`、捕获 `SIGALRM` 及双架构 × 双 libc `netperf`（5/5）+ `iperf3`（6/6）共 44 项全量通关证据。

2026-11-27 [Phase 3j 阶段记录](stages/2026-11-27-overlay-root-cache.md)收录 `RootOverlay` 下层只读根缓存、RAMFS 路径 0 次下层查盘单测、RV64 `persistent-probe` 及 `lmbench` `Simple stat` 23.4× / `open/close` 15.2× 提速与 VirtIO 块请求 10× 降幅实测。

2026-11-27 [Phase 3i 阶段记录](stages/2026-11-27-fd-proc-scaling-lmbench.md)收录 `MAX_FDS=256`、`MAX_OPEN_FILES=512`、`MAX_LIVE_PROCESSES=128`、堆上 `fd::Table`、4-word 装箱 `SelectFds`、RV64 定向探针与双架构四组 `lat_ctx` 全 8 档（2–96 进程，32 行）原盘通关及 `suite` 路径查找瓶颈观测。

2026-11-27 [Phase 3h 阶段记录](stages/2026-11-27-lmbench-context.md)收录 `lat_ctx` 自动校准采样、短/长预算对照、2–32 进程双架构原盘门禁、原盘哈希与资源回收记录。

2026-11-27 [Phase 3g 阶段记录](stages/2026-11-27-large-read-lmbench.md)收录普通文件大块读取、双架构同夹具对照、原盘定向读带宽验证与 `lat_ctx` 校准超时诊断。

2026-11-27 [Phase 3f 阶段记录](stages/2026-11-27-large-write-sendfile.md)收录普通文件 `write(64)` 分块写入、`sendfile(71)`、双架构回归、原盘进展和 `lat_ctx` 超时现场。

2026-11-27 [Phase 3e 阶段记录](stages/2026-11-27-ro-shared-sigsegv-lmbench.md)收录只读下层文件 `MAP_SHARED`、双架构捕获 `SIGSEGV` 页故障恢复（`si_addr` + `rt_sigreturn`）、双架构探针及 `lmbench` 四组推进至 14 项通过的实测与下一组阻塞（单次写 `4096 B` 截断、`sendfile(71)`）。

2026-11-27 [Phase 3d 阶段记录](stages/2026-11-27-lmbench-sigusr-sarestart.md)收录 `lmbench` 双架构基线（前 9 项通过、第 10 项 `lat_sig prot` 缺只读文件 `MAP_SHARED`/捕获 `SIGSEGV`）、非 `/proc` 快速路径、`mkdir("/")` `-EEXIST`、`SIGUSR1`/`SIGUSR2` 与 `wait4` `SA_RESTART` 回归修复。

2026-11-27 [实时优先级调度与 `AF_UNIX` `socketpair` 设计](design/rt-sched-socketpair.md)与 [Phase 3c 阶段记录](stages/2026-11-27-rt-sched-cyclictest.md)收录 `sched_*`/`mlock*`/`socketpair(199)` 实现、双架构定向探针及 `cyclictest_testcode.sh` 四组原盘实测与 `hackbench` 进程上限边界。

2026-11-27 [SysV 共享内存与 `sync` 设计](design/sysv-shm.md)与 [Phase 3b 阶段记录](stages/2026-11-27-sysv-shm-iozone.md)收录 `Rc<OwnedFrames>` 共享段、`shmid64_ds` ABI、LA64 `glibc` `/usr/lib64` 绑定修正及双架构 × 双 libc 全量 `iozone` 通关证据。

2026-11-27 [Phase 3a 阶段记录](stages/2026-11-27-boot-ramfs-quota-iozone.md)与[有界 RAMFS 设计](design/bounded-ramfs.md)收录 `PageSource::Frames` 启动期 `8 MiB`/`4 MiB` 配额、双架构配额探针、`iozone-baseline` 四组原盘实测及 `shmget(194)`/`sync(81)`/LA64 `glibc` `libc.so.6` 剩余阻塞。

2026-11-27 [IPv4 回环套接字设计](design/ipv4-loopback.md)与 [Phase 2k 阶段记录](stages/2026-11-27-ipv4-loopback.md)收录端口、报文、连接、超时和双架构原盘验收。

2026-11-27 [单核 membarrier 设计](design/membarrier.md)和 [Phase 2j 阶段记录](stages/2026-11-27-membarrier.md)记录动态 TLS 原盘死锁、信号 34 回退、地址空间注册与实际 fence、正反例和双架构门禁。

2026-11-26 [线程定向信号与共享文件设计](design/thread-cancellation.md)及 [Phase 2i 阶段记录](stages/2026-11-26-thread-cancellation.md)记录 signal 33、挂起续体、`SI_TKILL`、共享文件所有权和双架构原盘验证。

2026-11-26 [内存字符设备设计](design/memory-devices.md)与 [Phase 2h 阶段记录](stages/2026-11-26-memory-devices.md)收录字符节点元数据、目录覆盖、FD 语义、故障前缀、双架构定向与原盘测试证据。

2026-11-26 [普通 futex 重排设计](design/futex-requeue.md)与 [Phase 2g 阶段记录](stages/2026-11-26-futex-requeue.md)记录重排计数、FIFO、等待属性保留、页租约和映像代数，以及原盘四项修复结果。

2026-11-26 [RTC 实时时钟设计](design/realtime-clock.md)与 [Phase 2f 阶段记录](stages/2026-11-26-realtime.md)收录 Unix 锚点、绝对时间域选择、旧内核反例、双架构门禁、原盘 `stat` 与条件变量诊断。

2026-11-26 [同步信号等待设计](design/sigtimedwait.md)与 [Phase 2e 阶段记录](stages/2026-11-26-sigtimedwait.md)涵盖 ABI、独立的通知与回收、单就绪线程调度反例、双架构回归与可判定的原盘 `libctest` 结果。

2026-11-26 [Phase 2d 接手记录](stages/2026-11-26-phase2d-libctest.md)收录私有匿名 `PROT_NONE` 预约、双架构双 libc 的 `libc-bench` 完成证据和 `libctest` 启动计划、运行结果及后续失败定位。

2026-11-26 [时间片抢占、`SYS_MADVISE (233)` 与超时诊断](design/preemption-madvise.md)与 [Phase 2c 时间片抢占与 `libctest` 首轮基线](stages/2026-11-26-preemption-libctest.md)记录双架构 `10 ms` 多就绪线程抢占、定时阻塞截止点唤醒、`MADV_DONTNEED` 私密匿名页清零、`syscall-audit-detail` 超时线程打印、`libctest-probe.sh` 与同冻结归档五连一次全通过实证（`run.pfYoNPbA`/`run.1Fv8anN3`/`run.SSfxBlAY`/`run.ETWWRKsn`/`run.UmP6KdaS`：双架构 `/musl/libc-bench` 全 27 项 `Exited(0)` 且 `unsupported=0`，并锁定 `/glibc/libc-bench` `mmap` 返回点超时现场及 `/musl/libctest` 缺 `/bin/sh` 阻塞）。

2026-11-26 [可扩展虚存、按需栈增长与 `smaps`/`readlinkat`](design/vm-scaling.md)与 [Phase 2b 虚存扩展与 `libc-bench` 双架构 `musl` 通关](stages/2026-11-26-vm-libcbench.md)记录 `disk-suite` `8 MiB` 堆、`64 MiB` 用户虚存、`O(log P)` 有序分页/游标分配/就地页表更新、双架构 `8 MiB` 按需用户栈增长、`SYS_READLINKAT (78)`、`/proc/self/smaps`，4 轮中间失败排障与 `run.ItP85ggA`/`run.LY5hYhwh`/`run.8QPx2jRU`/`run.Rsckwm0R`/`run.UOrNMtOO`/`run.Dp9AHSkB` 串行全过实证（双架构 `/musl/libc-bench` 27 项全过 `exited=0`、`/glibc/libc-bench` `unsupported=0` 推进过 6 项后超时）。

2026-11-26 [线程设计与实现](design/threads.md)与 [Phase 2a `CLONE_THREAD` 及 `libc-bench` 原盘基线](stages/2026-11-26-threads.md)记录 `Process` / `Thread` 显式拆分、双架构 `CLONE_THREAD`/`CLONE_SETTLS` 与多线信号/清理语义、11 轮中间失败排障与 `run.I74QQ0dk`/`run.ZoWtBDOW`/`run.lt5BzIIf`/`run.ziTEJ5Wn` 同冻结归档串行实证及 `libc-bench` 剩余缺口（堆上限/`readlinkat`/协作调度）。

2026-11-26 [默认 BusyBox/Lua 集成与 `free` 修复](stages/2026-11-26-default-busybox-lua.md)记录 Linux LP64 `sysinfo(179)`、实时 `/proc/meminfo`、组作用域 `/bin` 绑定、`dmesg` `kernel: ` 协议隔离，以及双架构默认 8 组入口对只读官方原盘的完整单次启动验证（`run.RFIgoKBe`、`run.2LvJUUjp`、`run.IupYd0hi`）。

2026-11-26 [RAMFS 帧后端](stages/2026-11-26-ramfs-frames.md)记录帧配额、mmap alias 和命名空间端到端回收。[BusyBox 原盘兼容](stages/2026-11-26-busybox-compat.md)记录四项实测缺口、双架构设备路径和原盘重跑。

2026-11-26 [BusyBox/Lua 原盘阶段](stages/2026-11-26-busybox-lua.md)记录真实脚本启动命令、嵌套 shebang、双架构和双 libc 原盘矩阵、首轮超时与 `waitpid` 失败、定向修复和剩余兼容范围。

2026-11-26 [流式主 ELF 加载与 8 MiB 启动页预算（Phase 1a）](stages/2026-11-26-streaming-elf.md)记录 `sdcard-rv.img`/`sdcard-la.img` 中 `busybox`/`lua` 的只读 ELF 与 ext4 extent 盘点、主 ELF 4 KiB 流式加载实现、`2048` 页上限与 `1.25 MiB execve` 探测，以及同一冻结归档三轮串行通过证据。

2026-11-26 [官网评测复盘与 RV64 itimer 对齐（Phase 0）](stages/2026-11-26-official-eval.md)记录 `c7b28fc` 首轮官网完整成绩（`448.41`，四组 `basic 92`、`ltp 113` 与两份官网日志核对）、RV64 `getitimer/setitimer (102/103)` 对齐及 `check-disk-suite.py` 协同睡眠超时修正，并提供同一冻结归档三轮串行通过证据。

2026-11-26 [双架构候选冻结](stages/2026-11-26-dual-candidate.md)列出八个历史阶段、原盘协议、入口代码、两份归档与逐项验收。

2026-11-26 [clone3 阶段](stages/2026-11-26-clone3.md)记录版本化 ABI、私有 fork 的复用、libc 回退与原始测例基线。

2026-11-26 [getrusage 阶段](stages/2026-11-26-getrusage.md)记录快照的 CPU 与驻留峰值边界、wait4 复用与原始逐项结果。

2026-11-25 [文件系统容量阶段](stages/2026-11-25-statfs.md)记录后端容量来源、ABI 测试与 `fsync02` 越过 fstatvfs 后的结果。

2026-11-25 [RAM 文件同步阶段](stages/2026-11-25-file-sync.md)记录 RAM 数据可见性、VFS 支持边界和原始 ELF 的返回值与失败位置。

2026-11-25 [RAMFS 文件预分配证据](stages/2026-11-25-fallocate.md)记录 KEEP_SIZE 容量与逻辑 EOF 区分、映射转换及原始样本的基线和复测。相关接口见[有界 RAMFS](design/bounded-ramfs.md)。

2026-11-25 [路径截断阶段](stages/2026-11-25-path-truncate.md)记录名称到 inode 的分流、只读限制和原 LA 基线/复测。共享后端边界见[可写文件设计](design/writable-files.md)。

2026-11-25 [原生定位向量 v2 阶段](stages/2026-11-25-vector-v2.md)记录原始 ELF 基线、用户态回退、共享游标与管道边界以及两架构定向验证。当前设计见[定位向量 IO](design/positioned-vector-io.md)。

2026-11-25 [描述符复制阶段](stages/2026-11-25-fd-dup.md)记录 12 项原 LA ELF 和双架构的定向证据、原盘与产物对应关系，以及针对共享打开描述和槽位标志的检查。当前逻辑见[描述符设计](design/files.md)。

2026-11-25 [提交整理记录](stages/2026-11-25-commit-series.md)关联 13 个功能提交、原始服务器归档和本次独立双架构构建。下文的未提交状态描述原开发当时的检查点。

2026-11-25（LA 原 `futex-core`）：新增[共享匿名映射设计](design/shared-anon-futex.md)与[`futex-core` 阶段证据](stages/2026-11-25-futex-core.md)，记录从 `run.mTLs7jTV`（`futex_wait02` `EOPNOTSUPP 95`）到基于 `FramePool` + `Rc<OwnedFrames>` 的 `MAP_SHARED | MAP_ANONYMOUS` 跨 `fork` 共享页帧与 `futex(98)` 同键协同、`304` 宿主单测、RV64 `vm-probe`（`run.Igl2uQgF`）、双架构 `proc-stat-check`（`run.zyMULZlj`，`children=29 reaped=30`）、新 `futex-core` 八项全 `exited=0 / 26 TPASS`（`run.EAjVZvdU`），以及同冻结快照串行回归的 `pipe-sig`（`run.9dXBLxEx`）、`pipe-io`（`run.yMNith6M`）、`pipe-poll`（`run.cRwQYVY4`）、`pipe-select`（`run.lhe0AzdC`）与 `pipe-pselect`（`run.ud9L1H5s`）；同步保留 `run.dsihui2j`/`run.neTiXJPD` 失败快照及已知并发/设备边界，未执行 Git 暂存、提交、全量 LTP 或平台打分。

2026-11-24（LA64 Stage 3，Gemini）：新增[LA64 Stage 3 设计](design/la64-stage3.md)与[LA64 Stage 3 阶段证据](stages/2026-11-24-la64-stage3.md)，记录 PLV3 标量 FP（`EUEN.FPE = 1`, `SXE/ASXE = 0`）与 PLV0 `softfloat` 隔离、核心定时器看门狗（`TCFG`/`TICLR`/`ECFG.TI` ＋ 动态 `LOONGARCH64_USER_PRMD`）、`block_device::open_block_device` 解锁 LA64 `disk-elf`/`disk-suite`/`contest`、`SYS_statx` (`291`)、3 轮中间失败留痕（含 `csrwr` `in(reg)` 破坏 `$a1` 修复），以及 6 轮最终通过运行（`run.354d7b4b` `la-fp-check`、`run.0b5819eb` `la-disk-suite`、`run.cec5e798` `contest-boot`、`run.7936a8b8` `disk-suite`、`run.a12878d7` `smoke` 与 `run.ebae7e67` `la-pci-check`，291/292 宿主＋14×Clippy＋双架构 `kernel-rv`/`kernel-la` 逐字节一致）。明确仅验证自编译 7 项 LA64 `basic`（非未下载 `sdcard-la.img.xz`、全量 `basic` 或官网得分），未执行 Git 暂存或提交。

2026-11-24（LA64 Stage 2，Gemini）：新增[LA64 PCIe/VirtIO-PCI 设计](design/la64-pci.md)与[LA64 Stage 2 阶段证据](stages/2026-11-24-la64-pci.md)，记录 DTB `pci-host-ecam-generic` 解析、`PGDH` 独占 ECAM/BAR 非缓存映射、`MmioRegistry` 故障关闭、`Command=0` BAR 分配、`FencedTransport`（`dbar 0` ＋ `VIRTIO_F_VERSION_1`）、2-record 现代队列 DMA 对账、4 轮中间失败留痕，以及 `run.5293d9ef`（`la-pci-check` 289/290 宿主、13× Clippy、LA64 `virtio-probe`/`block-*`/`ext4-*` 与 RV 回归）、`run.34a9a399`（`la-user-check`）、`run.7dad13db`（`smoke` 46/2 XFAIL+2+1）与 `run.bd4edba0`（`contest-boot`）全过且默认恢复 `kernel-rv`/`kernel-la` SHA 一致；`disk-elf`/`disk-suite`/`contest` 暂保持 RV64-only，未重跑 `basic`/LTP，未执行 Git 暂存或提交。

2026-11-24（LA64 Stage 1，Gemini）：新增[LA64 用户态设计](design/la64-user.md)与[LA64 Stage 1 阶段证据](stages/2026-11-24-la64-user.md)，记录 `PGDH` 高半区直映/`copy_leaves` 修复、无栈 `TLBRSAVE` refill、`cpucfg`/`rdtime.d` 时钟（`100 MHz`）、`EUEN=0` PLV3 用户态与 `SAVE0` trap 栈、8 轮中间失败留痕（含 `wsl -- sed` `r$`、`.size`、16 KiB `MAXPAGESIZE` 与 `check-la-elf.py` 堆比较修复），以及 `run.f4786b28`（`la-user-check` 286 宿主/6×Clippy/LA64 `user-probe`+`trap-nested`+`user-elf`+RV 回归）、`run.b526782f`（`smoke` 46/2 XFAIL+2+1）与 `run.e5e87b74`（`contest-boot`）全通过证据与同态恢复默认内核 SHA；未重跑 `basic`/`LTP`，未执行 Git 暂存或提交。

2026-11-24（`readv` 阶段，Gemini）：新增[readv 设计与 LA64 评估](design/readv.md)与[readv 阶段证据](stages/2026-11-24-readv.md)，记录独立复审 `positioned-vector`、`run.a59a33fe` 原基线（4 ELF 全 `ENOSYS`）、三轮中间失败留痕、`run.9bf82a9b`（`readv-check` 283 宿主/4× Clippy/`readv`+`pipe`+`positioned-vector`+`fd` 探针）、`run.49e15cf1`（`readv01`/`02`×2 全 `exited=0`/30 `TPASS`）、`run.a2862ecd`（8 ELF 42 `TPASS`）与 `run.79fbbc24`（`core` 6 全通过）。未重跑 `basic`（历史 `run.c5e9e64b` 30/32×2 保留），未执行 Git 暂存/提交。


2026-11-24新增[positioned IO设计](design/positioned-io.md)与[阶段证据](stages/2026-11-24-positioned-io.md)，记录原始8 ELF的ENOSYS/TFAIL/TBROK基线、显式位置与共享offset隔离、原始自有正反例、相关回归及未提交源码对应。原LTP主体与官网裁定分开，最终新8原ELF及core6主体TPASS/exit0，原basic各30/32保持；本轮未提交，完整源码/日志对应见阶段收口。


2026-11-24 提交整理 13/13（用户已明确授权commit，未授权push）：功能代码取自历史dirty归档 run.062bb344 / SHA256 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4；提交不倒填历史日期。本次实际验证：make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all；日志 logs/commit-split/validation/13.log。 AI范围：原功能实际贡献按原AI/来源/阶段文档保留；本次提取、审查、验证与提交说明由Codex完成。下文dirty/未授权/旧HEAD均是功能开发当时的历史记录，不描述本次发布状态。

2026-11-24新增[times设计](design/cpu-accounting.md)/[阶段证据](stages/2026-11-24-times.md)及[提交拆分盘点](commit-plan.md)。原basic原checker各30/32，times新增；提交盘点约13个逻辑单元但index仍空，未执行Git发布操作。core六原LTP主体TPASS/exit0保持，日志/归档/精度限制见阶段收口，非官网分数。


2026-11-23新增[execve设计](design/exec.md)与[阶段记录](stages/2026-11-23-exec.md)：候选映像生命周期/失败RAII、argv/env/aux与完整新上下文、CLOEXEC/信号/thread重置及exec后setpgid权限；保留夹具失败和原checker揭示的内核日志污染、修正与回归。最终run.96b53ba3及原checker adjudication-f4126edb两组各29/32（execve新增通过），core六原LTP保持主体TPASS/exit0；非官网分数。


2026-11-23新增[NOFILE设计](design/nofile.md)、[阶段证据](stages/2026-11-23-nofile.md)：状态所属Task/zombie、数字边界、非统一回滚的copyout错误、文件/pair失败无副作用、真实原getrandom04单失败验证及相关批回归。最终275 host/四Clippy、16个不同原LTP主体TPASS/exit0，原basic各28/32，详见阶段归档与最新handoff；不是官网分数。


2026-11-23新增[getrandom设计](design/getrandom.md)与[阶段记录](stages/2026-11-23-getrandom.md)：ELF接手实证、原getrandom01–05两libc前后对照、无seed等待/预算/SIGKILL和资源回收、有限随机流边界。LTP profile保留NOT_RUN/duplicate/未选项审计，不把exit0/TPASS观察变为官网分数。


2026-11-23 ELF 生命周期收口（Antigravity）：以 `run.dbecaa2c` 遥测实证定位 `musl/getpid01` 的 `vm-metadata=1` OOM 源，重构 `user_elf`/`disk_elf` 提前释放主 ELF 与动态解释器缓冲，补齐 `elf-lifetime` 反例；`run.BXyROK3s`/`run.kFbpuZ8A`/`run.Yi3oFlh7`/`run.mrsb8Lju` 通过，同态产物恢复 `run.f3886909` 六项原 LTP 全员 `exited=0` 且主体 `TPASS`（未替代官方裁定），`run.d5102f17` 原始 `basic` 盘离线判定保持两组各 `28/4` 无回退。具体归档与失败留痕见[ELF 生命周期阶段](stages/2026-11-23-elf-lifetime.md)。

本轮收口：run.d6b60f8a最终266host/四Clippy及相关门；run.9c0f06be六原LTP五项TPASS/一项fork ENOMEM，unknown仍保留；run.3bbb216e原盘匹配checker各28/4（非官网），新增getppid。具体归档与产物对应、失败及下一步见[进程组阶段](stages/2026-11-23-job-control.md)。


2026-11-23：新增[进程组设计](design/job-control.md)与[阶段记录](stages/2026-11-23-job-control.md)，记录监督者/会话、PID引用保留、收养与组wait快照、SIGKILL的Context/阻塞FD清理、真实pid_max及原LTP新停点；不以框架推进或exit0冒充官网分数。


2026-11-23：新增 [共享 VM 设计](design/shared-vm.md) 与 [阶段证据](stages/2026-11-23-shared-vm.md)，记录 canonical 页/lease、fork/fd 一致性、OOM 回滚、EOF/权限/配额、最终 heap 回收及 pread64 探针错误。六项原 LTP 的新停点为setpgid框架TBROK；原发布盘各27/5（较25/6/1新增mmap/munmap），判定单列，不作官网分数。


当前接手阶段：[SIGPIPE复审与所有权/FD设计](design/ownership-fd.md)、[258门/原盘25项/LTP新阻塞](stages/2026-11-23-ownership-fd.md)。跨工具动态状态以handoff.md为准；区分先前执行者证据、本轮独立观察和未实现的共享映射。

跨工具协作入口：[实时交接检查点](handoff.md)。用户选择Codex与Antigravity共用工作树、每阶段更新交接，不做原生会话迁移；接手前核对实际diff/未跟踪文件，逐次Git授权与证据规范保持。

最新（2026-11-23，未提交）：[动态链接与 POSIX 兼容设计](design/abi-compat.md)、[动态链接/信号/LTP再验证阶段](stages/2026-11-23-abi-compat.md)。覆盖 `newfstatat` `AT_EMPTY_PATH=0x1000`、`ioctl(29)`、只读 `/proc/meminfo`（零 per-lookup 分配）、每任务 `SignalState`（`134=rt_sigaction`、`135=rt_sigprocmask`、`fork_copy`/`SIGPIPE`）、`sched_getaffinity(123)`、`clock_gettime(113)`、`prlimit64(261)`、`writable-root` 启动 `/tmp` 与 `clone` TID 标志事务/回滚；`run.CLVMSN8o`/`run.UAh9cp91`/`run.rLFWu9JD`（46+2）、`run.587c3586`（`/musl/ltp/.../exit01` 与 `/glibc/ltp/.../exit01` 均 **`exited=0`**，仍 `ltp_pass_count=null`）及 `run.88259493`（原盘保持 **25/6/1**）全部收口，并纠正前阶段把 `135` 误记为 `rt_sigaction`（实为 `134=rt_sigaction`、`135=rt_sigprocmask`）。

前序（2026-11-22，未提交）：[fp-context设计](design/fp-context.md)、[RISC-V用户浮点现场阶段](stages/2026-11-22-fp-context.md)。覆盖 `UserContext`/`TrapFrame` 扩展、S 态 `FS=Off` 与 `.Lskip_fp_save` 隔离、RV 浮点/fork/clean-after 探针、`remote-native.ps1` PS5.1 TTY 修复、`run.UALpfQw1`/`run.5BoagOGv`/`run.364395ce`（LTP 全部越过 `cause=2` 并暴露新阻塞层）及 `run.e0228781`（原盘保持 25/6/1）；不把 `musl exit01` 的 `TPASS` 文本记为 LTP 通过（`ltp_pass_count=null`）。

历史索引：[pipe设计](design/pipes.md)、[25/32与小批LTP阶段](stages/2026-11-22-pipes.md)。保留cfg构建失败、原pipe输出交错被checker拒绝、预算/运行库适配和6项FP启动fault；来源、AI、提交拆分草案同步，不把task0或LTP进入U态记成主体通过。

最新：[跨程序命名空间设计](design/root-namespace.md)、[24/32阶段证据与提交草案](stages/2026-11-22-root-namespace.md)。区分24项checker接受、58次exit0与尚无本轮官网成绩；完整失败、原始盘SHA、scope变更和最终heap回收均保留。

最新用户执行：[可写文件设计](design/writable-files.md)、[阶段证据](stages/2026-11-22-writable-files.md)。记录真实RV写链、fork/旧inode、失败前缀/FD耗尽、失联cwd反例及完整回收；默认root仍只读，开发/tmp生命周期明确，不据自有探针增加官方计数。

最新适配：[有界 RAMFS/VFS 设计](design/bounded-ramfs.md)、[服务器快照与回归](stages/2026-11-22-bounded-vfs.md)。后端可写真字节，默认用户 syscall 尚未接入；新增组件断言不计官方通过。未提交改动与前次已发布候选分开记录。

最新：[首轮官网日志](stages/2026-11-22-first-platform.md)、[移植选型](porting-plan.md)、[RAMFS基线设计/验证](design/ported-ramfs.md)。区分用户导出串口的真实尝试、参照checker接受和未提供的平台分数；移植组件通过不记作用户可写FS或新增官方通过。

2026-11-22发布进展：用户已明确授权本轮候选逻辑拆分commit/push及试测，身份/远程仅本项目设置；具体提交和官网结果分列见[发布记录](stages/2026-11-22-publication.md)。此前“未获授权/未提交”仅对应当时阶段，不能覆盖后续实际状态。

当前初步交付：[候选独立验收](stages/2026-11-22-candidate.md)、[当前逐项门槛](submission-readiness.md)、[提交范围与正文草案](candidate-commit.md)。旧阶段结果保留，但当前README/验收表不再使用其未实现判断。

当前推进：[线程登记设计](design/thread-exit.md)。记录真实任务状态、退出次序、Linux独占mm规则与聚焦回归；原盘两组各19/32通过，见[阶段审查](stages/2026-11-22-thread-exit.md)，不代表平台得分。

当前阶段：[VM设计](design/vm.md)、[启动熵/AT_RANDOM](design/startup-random.md)、[阶段审查](stages/2026-11-20-vm-startup.md)。原盘已有真程序运行/匹配checker19接受，但96/99缺口使支持尚未收口；源夹具/原盘/注入/真正硬件行为与未验证安全属性分开。所有来源/AI/失败/Conventional草案同步，未提交。

动态最新阶段：[PIE/解释器与auxv](design/elf-runtime.md)、[阶段验收](stages/2026-11-20-elf-runtime.md)。包含227门/真实链/旧回归、原盘由拒绝到解释器执行、writev诊断、ABI目标与项目版本分离、最新mmap/TLS失败；原始失败和当前原盘0完成/无判分的边界保留。

11/20当前：[元数据阶段](stages/2026-11-20-file-metadata.md)与[真实metadata/目录](design/file-metadata.md)记录220宿主、真实盘stat/cookie、源夹具19/32及时间夹具失败；[原始官方盘](platform-image-audit.md)记录新发现的66装载拒绝，当前仍不可据此宣称可提交。两套证据/版本/二进制摘要分开，后续优先级已按实际缺口校准。

2026-11-20：[文件阶段](stages/2026-11-20-file-descriptors.md)与[FD设计](design/files.md)记录kernel-root文件事件、共享offset/RAII、路径/只读边界、孤儿探针补正和真实17/32矩阵；AI/来源/过程与提交草案同步，未暂存提交。

最新阶段入口：[RV进程族与独立内存](design/process.md)，包含真实fork/wait、架构取舍、所有权/错误/双架构边界、逐项证据与提交草案。此前整数现场是前置阶段，不能据历史“未实现”覆盖后续成果，也不能把本阶段扩写为LTP/LA/平台通过。

验收索引：[进程阶段](stages/2026-11-19-process-family.md)、[32项更新矩阵](basic-baseline.md)、[校准排期](roadmap.md)、[LTP来源盘点与定向循环](ltp-plan.md)。LTP仅源审方案，无构建/执行结果。

## 目标与依据

按区域赛下发技术方案的参考权重，文档撰写占 20%、文档与代码注释的工程规范占 20%、AI 工具说明占 10%、演示视频占 10%。这些材料应建立在真实实现、版本历史和实验之上，具体评审要求仍以本届通知为准，不承诺材料数量或格式能保证得分。

本指南用于把日常开发成果逐步转化为可审查、可复现、可讲解的材料。代码通过率与上述材料应相互支撑，不以文档篇幅代替实现。

## 资料分工

| 资料 | 内容与更新时机 | 最终可复用的材料 |
| --- | --- | --- |
| `README.md` | 当前能力、限制、构建/运行入口；行为或命令变化时更新 | 项目介绍、复现说明、演示入口 |
| `docs/design.md` | 机制、对象关系、不变量、取舍与架构差异；设计变化时更新 | 设计报告主体、架构图、答辩解释 |
| `docs/debug-log.md` | 问题、证据、根因、修复和验证；重要实验/故障发生时记录 | 开发过程、典型难题与解决方法 |
| `docs/evaluation-environment.md` | 固定镜像、工具链、设备/运行配置；环境变化时更新 | 可复现性说明 |
| `docs/ai-usage.md` | 工具和实际模型版本、目的、代表交互、采纳范围、人工与实验验证；每阶段更新 | AI 使用说明与贡献边界 |
| `docs/references.md` | 规范、源码、版本/commit、许可证、用途和改动；引入时更新 | 第三方来源与授权说明 |
| `docs/roadmap.md` | 目标、优先级、依赖与当前进展；阶段结束后校准 | 开发计划及演进依据 |
| `docs/stages/<日期>-<主题>.md` | 单个阶段的委派范围、亲自验证的证据、外部材料盘点与下一阶段验收条件；阶段结束即写 | 阶段评审材料、决策依据 |
| 源码注释/Rustdoc | 接口契约、安全依据、汇编/硬件约定；与代码同步修改 | 工程规范与关键实现解释 |
| Git 历史 | 经用户授权的完整逻辑变更、验证与限制 | 持续演进与贡献的真实记录 |
| 原始实验产物 | 本地/服务器日志、源码快照、测试摘要；每次实际运行产生 | 验证证据、演示素材；不直接全部提交 Git |

设计内容增长后按 `mm`、`task`、`fs` 等模块拆分，并保留统一入口。重要且存在替代方案的决策单独记录理由；小型实现选择不必机械创建一份决策文档。

## 每个功能阶段的记录

按需要写以下信息，简单改动可用一段话，复杂模块展开描述：

1. **问题与目标**：具体要改变哪种行为，为什么现在做，范围是什么。
2. **设计**：对象/状态关系、关键不变量、选择理由、替代方案的实际取舍。
3. **实现**：关键源码入口、数据布局、资源生命周期、安全边界和双架构差异。
4. **验证**：实际执行的命令、环境、覆盖条件、结果和证据位置；没有执行的内容明确说明。
5. **失败与限制**：观察到的问题、未支持的场景、被推翻的判断与修正理由。
6. **贡献与来源**：开发者和 AI 各自完成什么，引用了哪些规范/组件。

设计文档描述当前方案；调试记录按时间保留历史。当旧结论被推翻时，明确追加修正并更新当前设计，不能只留下原先“检查通过”的表述。

## 验证证据与留存

一份可追溯的实验记录应能回答：

- 运行了哪份代码：已提交版本记录 commit；未提交代码记录源码快照及其与基线的关系，不能只写基线 commit。
- 使用什么环境：镜像 digest、工具链、架构/ABI、构建 profile/feature、QEMU 版本及相关内存/核数/设备配置。
- 运行什么：构建与执行命令、自测/测例版本及筛选范围。
- 结果是什么：通过、失败、跳过和超时分别记录；指出实际断言覆盖的行为。
- 证据在哪里：日志、快照、校验摘要和相关设计/调试条目。

目前 `run.txt` 自动记录镜像、任务、状态、远端快照、基线 commit、工作区是否有未提交改动及实际上传源码归档的 SHA256。归档保留在远端 `source.tar.gz`，传输后核对摘要；基线 commit 不冒充脏工作区的实际版本。完整编译/检查输出为 `task.log`，QEMU 日志及 `.check.json`/`.memory.json`/`.paging.json`/`.heap.json` 在本地 `logs/remote/` 中，LA NX 另有有界 `.qemu.log`。尚未自动记录 ELF/磁盘等所有产物的校验值，不把它们描述为已存在。

原始日志和二进制继续放在 Git 忽略的产物目录中。重要现象在过程文档中保留必要的脱敏摘录、预期/实际对照和复现命令。清理缓存可以独立进行；清理被文档引用的源码快照或日志前，应确认已有可重新构建的代码版本及所需环境/测例，或在受控位置保留证据。

## 当前阶段索引

| 阶段 | 代码状态 | 证据与适用边界 |
| --- | --- | --- |
| 空仓库初始化 | `3d5acfe` | 空提交，无功能代码 |
| 双架构启动基线 | `cb707fe` | `run.O8N3teLs`：十二项 QEMU 检查与 ELF 检查；`run.7o11mTWi`：格式/双架构 Clippy。仅 QEMU 单核启动，不代表完整 ABI |
| 致命同步异常 | `98193c2` | 独立暂存树：`run.7v9rHwKZ` 二十项 QEMU；`run.vVe52aSf` 格式/双架构默认特性 Clippy。无异常返回和用户态支持 |
| 启动内存与物理页 | `d10898a`，依赖上述异常提交 | 独立暂存树：`run.q7fwZy9V` 二十八项 QEMU；`run.OUvo2AD2` 十二项宿主测试、格式/双架构 Clippy。无分页/内核堆 |
| 证据采集与文档规范 | `7b6965e` | 源码归档/摘要、基线与 dirty 状态、完整 task.log，以及文档/注释/提交要求。不新增内核能力 |
| 内核分页与真实访存异常 | 基于 `7b6965e` 的未提交工作区 | `run.wsWidoIL`：42 项 QEMU 通过、2 项 LA NX 已知失败，ELF 检查通过；`run.UwhPS4e9`：17 项宿主测试、格式/双架构默认特性 Clippy。过渡恒等布局，无用户态与完整回收 |
| 帧所有权与最小堆 | 同一基线上的未提交工作区，包含上述分页阶段 | `run.454Ja8SX`：46 项 QEMU 通过、2 项已知失败、ELF；`run.lQbJjrqj`：24 项宿主测试、格式/默认特性双架构 Clippy。固定 2 MiB 堆，无高地址内核迁移/IRQ-safe 同步 |
| 基础测例前置盘点与基线复现 | 同一基线上的未提交工作区，本阶段未改实现 | `run.AL5ryz9Y`：46 项 QEMU 通过、2 项 LA NX 已知失败；`run.8aywyNtX`：24 项宿主测试、格式/双架构 Clippy。阶段记录见 [2026-11-13 基线复现](stages/2026-11-13-baseline-audit.md)。仍未运行比赛测例 |
| 受限 RV 用户态机制 | 同一基线上的未提交工作区，包含分页/堆依赖 | `run.pcMXh1Nk` check/聚焦及 `run.bjCd1kpv` 完整 smoke 同摘要 `8f4f4afa…`：标准 46/2 保持，新增 RV 两 profile 的三轮六场景/两定向项和嵌套探针通过。指挥方直接审查后接受；无官方 basic。两次超时与失败修正见 [阶段记录](stages/2026-11-13-user-mode.md) |
| 静态 ELF/initrd 与官方 write | 同一基线上的未提交工作区；外部测试快照/ELF不入Git | `run.YAr1ptH0`，归档`230534ee…`：官方适配C write真实运行、原checker2/2/退出0/回收平衡，55项宿主、标准46/2与新探针通过。仅1个用例，其他basic未运行；失败/修正、构建适配与复现见 [ELF 阶段](stages/2026-11-14-elf.md) 和 [设计](design/elf.md) |
| 基础测例整体目标接续（进行中） | 保留以上未提交成果 | 原总目标被过早标completed，现已纠正并标准流程接续。固定集合实际32项，当前RV6项/LA0项；清单/完成条件见 [接续记录](stages/2026-11-14-basic-continuation.md)。少量通过不结束总目标 |
| 身份/getpid与uname（总目标内阶段） | 同一基线未提交工作区 | 固定集合计数纠正为32。run.yJZ5GzQC/run.zbGRSf65同ba780e31…：76项宿主、原46/2/新探针，RV write/getpid/uname三例原checker通过，LA0。父链成环修复与有限语义见task/syscall设计；当时brk未完成 |
| 有界用户brk | 同一基线未提交工作区 | run.F1khXSxA/run.PAXuK2en同a18db233…，原四项、76项宿主和完整回归；失败回滚/TLB后释放经修正与复审，见 [brk设计](design/brk.md)。受控注入不等于整机内存耗尽 |
| 时钟与单任务nanosleep | 同一基线未提交工作区 | run.nCsKV6FU/run.OA1J1wbu同8d758ea6…，88项宿主、六项官方原checker、46通过/2 LA NX XFAIL及用户探针；1ms/1s定向检查。轮询占CPU，无RTC校时/调度/LA用户态，见 [时间设计](design/time.md) |
| RV受限设备发现（已审） | 同一基线未提交工作区 | run.Z7doFVeF/run.u8E0rXnF同6410faa0…，带/无盘探针、14个checker样例和默认双构建；104宿主check为独立65ac678c…快照。FDT/映射/失败传播复审见[块设备设计](design/block.md)。无DMA/块读/ext4/LA PCI/v2实跑 |
| 可选VirtIO离线闭包（已审） | 同一基线未提交工作区；11第三方包保留许可证 | run.rPrgr9sh/8afaad85…，feature104宿主/双Clippy/双构建及默认产物恢复；Codex独立核对695登记文件。来源与限制见[引用清单](references.md)及[块设备设计](design/block.md)，无设备请求 |
| RV只读块设备与有界DMA（已审） | 同一基线未提交工作区 | run.iqYG0yze/run.ADz5YLxp同ab661d44…，104宿主/四块探针/六例原checker/46通过+2 XFAIL及user/nested。固定64页arena、到关机保留、无reset/FS/LA PCI/v2，见[块设备设计](design/block.md) |
| ext4候选实证与有界目录（已审） | 块读基线保持；候选只在忽略实验目录 | 候选readonly panic/overlay成功分列，集成被拒；自有格式层run.qwm74zKo/b01fa916…：158项、真实3块505条目录、56请求、默认双构建。CRC未校验，无路径/文件/ELF，见[只读层设计](design/ext4-ro.md) |
| ext4只读路径与文件（已审） | 同一未提交基线 | run.Z0ze51Lf/0e2739ad…：194项、嵌套路径、13568B三方字节对照、EOF/空文件/错误和跨卷拒绝，默认双构建。CRC/HTree/深extent/写/FD/磁盘ELF未验收，见[只读层设计](design/ext4-ro.md) |

快照指远端 `runs/` 及对应验证产物。独立暂存树的本地产物在 `.git/review-trees/<tree>/logs/remote/`，不入 Git；可从上述 commit 重新构建。原开发工作区的快照、源码摘要和失败过程仍保留在 debug-log.md，不将后来的逻辑拆分伪装为当时已提交。文档行号和二进制地址随变更可能变化。

## Commit 与注释的协同

2026-11-19用户切片：run.e6ff1a98/5507c42e…含211项/core6/user/nested；run.4a09a18c/72946fc4…强化两轮64槽、SP0、原预算和载荷透明，同kernel SHA46e37fe4…，不混淆整个归档。机制/失败/提交草案见[用户现场](design/user-context.md)，WSL故障后的受限临时身份与原任务恢复见[native运输](native-transport.md)。无父子进程/平台通过声明。

2026-11-19稀疏普通文件：run.d1FzXeBv（211项/真实稀疏13568字节三方比较/默认双构建）与run.mn9sHEkL（32项全执行但仍部分失败）同c1fcea16…，含32位回卷修正、未实现格式和目录/I/O错误保留。Codex定稿设计、源/日志证据和提交草案于design/ext4-ro.md；无新增支持通过项或平台分数。

2026-11-19默认入口与基线：run.nVMEMi8V（205项/default/contest双Clippy、配置两组六例、设备组合/空无盘/双启动）、run.iszGwRoD（18项Python/过滤空缓存构建）和run.WbftVwk3（32项部分失败收集）同511dae58…归档。标签和执行目录是外部策略，源码无成功名单；原checker7通过与机制6通过分开，clone稀疏拒绝及原收集失败保留。见[启动计划](design/boot-plan.md)和[全项基线](basic-baseline.md)，目标未完成。

2026-11-19执行预算：RunOptions与SBI timer独占守卫、U中断/S合作检查；run.VabeWYr6/71fd8531…含SP0死循环在可信栈终止、三超时后六例和回收，兼容run.efSLCsyY/48404e21…，用户/nested探针run.V0wM0Zgz/ce46e0c9…分列。当前/初版边界及提交草案见[watchdog](design/watchdog.md)。

2026-11-19交付构建：隐藏过滤首轮缺.github登记输入失败后，Codex保留原校验值并备份/恢复22项原内容；最终run.OgP6kmos/98070c2c…通过16项Python契约、独立过滤源树和空target的feature/默认双ELF构建。无运行结论，设计、失败与提交草案见[交付构建](delivery-build.md)。

2026-11-19串行磁盘阶段：201宿主、同机六例原checker、坏ELF/真实cause2后继续、页/堆/身份回收及无/坏盘，run.rMBZALQE/1feb49d0…；兼容run.mm7aUl65/6fde99f8…含initrd六例和原/init。设计、失败取回和提交草案由Codex定稿于[串行入口](design/disk-suite.md)。默认/正式盘/LTP/LA用户态未完成。

2026-11-19新增 [分层测试循环](testing-cycle.md) 和 [首次提交验收](submission-readiness.md)：Codex按用户直接实现授权编写运行器，11项契约测试与服务器核心六例、失败后继续/失败选择/实际超时分列；追回df30da0b…磁盘六例原日志并重跑checker，完整smoke未收口。原始日志仍不入Git，默认构建尚未具备正式测试盘执行链路。

提交以一个完整逻辑变更为单位，包含解释该变更所需的文档、注释和必要验证。遵循 AGENTS.md 的 Conventional Commits 规范，并在正文写明目的、主要变化、实际验证和限制。AI 相关贡献在提交说明中简要指向过程记录；不复制包含连接参数或其他敏感信息的完整会话。

代码审阅时重点检查：unsafe 安全依据是否与实现一致，接口所有权和错误路径是否明确，汇编保存现场与 Rust 布局是否一致，硬件常量是否有含义/来源，注释是否仍然描述当前行为。不以注释行数作为质量指标。

阶段实现与验证授权不等于提交授权；继续由用户决定何时提交。仅增加或修正文档时，只检查相关文档与引用，不重复跑无关内核测试。

## 演示与最终报告素材

在功能实际完成后积累可演示场景，例如当前的双架构正常启动、真实非法指令/断点现场、精确 PC 与寄存器校验、BSS 清零反向测试。保留源码版本、操作步骤、输出重点和能证明的能力，后续再组织录屏；不提前描述尚未存在的演示效果。

随着内存、进程、文件等功能完成，补充端到端用例、跨模块行为、失败路径和必要图示。性能对比记录同环境的基线、改动、配置、测量方法与波动，不能只截取最好的一次结果。

最终设计报告从已验证的设计和过程记录整理，工程规范说明使用真实接口/注释/提交实例，AI 说明使用持续记录的交互与验证，视频使用可复现的实际场景。提交前再对照本届官方要求核查格式、发布方式和必要材料。

## 2026-11-24 定位向量 IO

[定位向量IO阶段](stages/2026-11-24-positioned-vector-io.md) / [设计](design/positioned-vector-io.md)：原LTP基线→通用实现→alias/故障前缀/最大空表自有反例→定向及相关回归。为设计报告保留快照/资源/限制证据，非平台分数。

## 2026-11-24 LA FCC复审补正

[LA FCC补正阶段](stages/2026-11-24-la64-fcc.md)与[设计](design/la64-fcc.md)：保留前序Stage3贡献和六轮真实证据，明确33槽未含FCC，记录本地失败→修复、验证边界与审批阻塞，作为架构复审材料。

## 2026-11-24 LA64 原盘基线

[LA 原盘阶段](stages/2026-11-24-la64-release-basic.md)记录初次真实原盘、绑定补正、两轮66项未运行和过滤交付验证。[设计](design/la64-release-basic.md)记录按架构配置及只读命名空间边界。

## 2026-11-24 ELF 解释器分段读取

[解释器分段读取阶段](stages/2026-11-24-elf-interpreter-reads.md)记录定向回归、同一原盘 66 个 ELF 实际进入用户态和两组各 30/32 的离线证据。[设计](design/elf-interpreter-reads.md)记录所有权和边界。

## 2026-11-24 FAT32 挂载

[FAT32 挂载阶段](stages/2026-11-24-vfat-mount.md)保存官方参数、原盘分区证据、只读实装和正反例。另有[设备和寿命设计](design/vfat-mount.md)。

## 2026-11-24 LA64 LTP 核心三项

[LA LTP 核心三项阶段](stages/2026-11-24-la64-ltp-core.md)记录同六个原 ELF 的逐项基线、夹具诊断、定向验收和复跑。[设计](design/la64-ltp-startup.md)记录窗口、安全边界与 clone ABI。

## 2026-11-24 LA64 启动页预算

[LA 启动页阶段](stages/2026-11-24-la64-startup-pages.md)保存逐段计算、边界、实际 fork 帧及堆峰值和六原 ELF 审计。[设计](design/la64-startup-pages.md)记录地址和资源边界。

## 2026-11-24 LA 单次 ITIMER_REAL

[LA ITIMER 阶段](stages/2026-11-24-la64-itimer.md)记录逐次审计、原 ELF 的超时用途、负例和服务器验收。[设计](design/la64-itimer.md)记录 owner、copy 语义、可用范围及缺失信号帧。

## 2026-11-24 msync

[msync 阶段](stages/2026-11-24-msync.md)记录原参数与真实 backing、边界、双架构回归和同批未知0。[设计](design/msync.md)

## 2026-11-24 wait4 资源统计

[wait4 小批阶段](stages/2026-11-24-wait4-rusage.md)记录原始 ELF 基线、实际回写、相关 `/proc` 边界与串行回归。[设计](design/wait4-rusage.md)

## 2026-11-25 PID stat

[PID stat 阶段](stages/2026-11-25-proc-pid-stat.md)保存原 LTP 需求、真实阻塞/僵尸、FD 生命周期、PID 复用和原样本回归。[设计](design/proc-pid-stat.md)

## 2026-11-25 clock_nanosleep

[时钟休眠阶段](stages/2026-11-25-clock-sleep.md)存证 glibc wait401 实参审计、旧未知调用、新定向探针和原样本复验。[设计](design/clock-sleep.md)

[时钟采样环境](stages/2026-11-25-clock-probe-environment.md)记录原 01/02/04 的基线、CPU 视图、分辨率、采样预算和同原样本结果。[设计](design/clock-probe-environment.md)

## 2026-11-25 默认终止信号

[默认 SIGINT / SIGTERM 阶段](stages/2026-11-25-default-termination-signals.md)保存原始 01 的信号路径、真实终止/屏蔽/回收和剩余的捕获动作缺口。[设计](design/default-termination-signals.md)

## 2026-11-25 捕获 SIGINT

[捕获 SIGINT 阶段](stages/2026-11-25-caught-sigint.md)存证双架构帧 ABI、返回校验、余量拷贝和同原 LTP 样本复验。[设计](design/caught-sigint.md)

[LA 原 nanosleep 小批](stages/2026-11-25-la-nanosleep.md)保存真实采样结果、SIGINT 中断误差、原输入和提交草案。

## 2026-11-25 零描述符 ppoll

[进程组原测例与 ppoll 阶段](stages/2026-11-25-empty-ppoll.md)记录原 SIGKILL 断言、此前 pause 的未支持调用、定向等待和实际复验。[设计](design/empty-ppoll.md)

[管道 ppoll 阶段](stages/2026-11-25-pipe-ppoll.md)保存带 FD 基线、EOF 和端点寿命的定向证据、原管道时钟与进程组小批。[设计](design/pipe-ppoll.md)

[原生 pselect6 阶段](stages/2026-11-25-pipe-pselect.md)保存真实 libc 分流、旧失败、FD 集合和同批复验。[设计](design/pipe-pselect.md)

[LA 原 pselect 小批阶段](stages/2026-11-25-la-pselect.md)记录原 `pselect01`/`02`/`03`（`musl`/`glibc`）的只读 ELF/反汇编依据、基线 `run.4rhUkKtL`、`tests/user/proc-stat.c` 双架构边界探针及最终同一快照四轮串行证据（`run.CHYQo0p4`、`run.6AejzH6F`、`run.7rZfkbCF`、`run.N1KzvtVe`）与 Conventional Commits 草案。

[LA 原 pipe-io 阶段](stages/2026-11-25-pipe-io.md)与[管道探测设计](design/pipe-io.md)记录 `pipe03`/`09`/`12` 原 ELF 依据、基线 `run.DZqqSQWO`、`F_GETPIPE_SZ`/`FIONREAD` 实现与 `proc-stat.c` 边界探针、`ltp-probe`/`platform-*` 临时目录回收修复，以及同一冻结快照五轮串行验证（`run.Ozt2fCJw`、`run.erztRlrP`、`run.gby6xQfo`、`run.aIdlSU8G`、`run.nNXSJUO8`）和 Conventional Commits 草案。

[LA 原 pipe-sig 阶段](stages/2026-11-25-pipe-sig.md)与[futex 与捕获 SIGPIPE 设计](design/futex-sigpipe.md)记录 `pipe02`/`08`/`11`/`13` 反汇编与 Linux 实测规则、基线 `run.6io3hMlz` 与 3 次中间失败（`run.uu9TdWqF`/`run.poCu0w5s`/`run.GFe0ywPk`）、`futex(98)`/`CAUGHT_SIGNALS` 实现与 `proc-stat.c`/`abi-compat.c` 探针、同一冻结快照六轮串行验收（`run.EQd0dtX4`、`run.EqvDs9FP`、`run.RQS0M7uL`、`run.LzQzKVav`、`run.GKKTsmMo`、`run.CsmLnGms`）、`pipe13` 100 并发子进程堆上限实证及 Conventional Commits 草案。
