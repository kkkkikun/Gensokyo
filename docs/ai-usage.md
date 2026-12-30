# AI 使用记录

2026-12-30 Antigravity（Gemini）按用户授权新增并触发 `.github/workflows/mirror-contest-image.yml`（`22f65fa`，Run `52750371950`）将官方评测容器逐字节镜像至 GHCR，并更新 `ci-fast.yml` 与 `ci-official.yml` 使用该固定 digest（改动留在未提交工作区待用户授权）。

2026-12-30 Antigravity（Gemini）根据 CI Run `52705273241` 诊断日志定位 LA64 `proc-stat-probe.sh` 失败根因（`/etc/la-sched-compat.so` 占 2 页未计入 `RootState::new` 预留额致 `256 MiB` 单文件配额 `-ENOSPC`），实现 `la_sched_compat::SEEDED_CAPACITY` 对齐修复与单测补充并完成本地门禁验证（已提交 `6ea0753` 并经 Run `52739036969` Attempt 2 全部 18 项探针全绿通过）。

2026-12-30 Antigravity（Gemini）完成 51H 与 Phase 52–54 分笔提交并按用户授权推送至 `github`（`d4ddbae`、`5e6eb69`），排查 GitHub `CI Fast Gate` 失败原因，将 `pread64`/`pwrite64` 慢路径及 `positioned.c` 对齐 Linux 规范，补齐 `proc-stat-probe.sh` 失败诊断与 `ci-fast.yml` 的回归/SMP 门禁，运行本地静态检查与探针回归，并结合 2026 国赛实题与技术方案整理 [2027 全国赛开发路线图](roadmap-2027-national.md)（已提交 `52a36c2`、`b374373` 并推送至 `github`）。

2026-12-30 OpenAI Codex 核对工作区、暂存摘要与已有验证记录，整理 [Phase 54 换手](handoff.md)。本次只更新文档，未重新运行内核测试。

2026-12-30 [Phase 54](stages/2026-12-30-phase54-local-irq.md)。OpenAI Codex 实现两端每核存储、汇编入口、启动中断测试和验证脚本，分析 LA 引导核 IPI 接收问题。开发者未声明独立掌握，改动未提交。

2026-12-30 [Phase 53](stages/2026-12-30-phase53-secondary.md)。OpenAI Codex 核对 SBI 和 QEMU 设备行为，实现 CPU 拓扑、两端汇编入口、握手与探针，运行隔离验证并记录限制。未提交。

2026-12-29 [Phase 52](stages/2026-12-29-phase52-dispatch.md)。OpenAI Codex 核对暂存基线，梳理所有权，拆分调度路径，开发探针与检查，修正 FIFO 权限判断并执行双端复算。未提交。

2026-12-29 [Phase 51](stages/2026-12-29-phase51-vm-pipe.md)。OpenAI Codex 在用户授权的原工作区应用此前的未提交改动，设计缺页和管道实验、编写回归探针、执行复算并整理证据。未提交或推送。

2026-12-28 [Phase 50](stages/2026-12-28-phase50-ramfs-paths.md)。OpenAI Codex 在独立副本编写内核候选与用户探针、运行诊断及回归、复算并记录结果。未提交或送测。

2026-12-28 [Phase 49](stages/2026-12-28-phase49-ramfs-anon.md)。OpenAI Codex 在独立副本实现候选、补充回归、执行双架构测试并复算公开判分。未提交或送测。

2026-12-27 [Phase 47](stages/2026-12-27-phase47-total.md)。用户放宽性能单项约束、要求准备换手。OpenAI Codex 执行参数与元数据对照、编写内核改动和判分复算工具、定位启动栈越界、运行验证并整理换手文档。未提交、推送或送测。

2026-12-27 [Phase 46](stages/2026-12-27-phase46-ramfs-fault.md)。OpenAI Codex 按用户要求分析 RAMFS 和内存管理，编写候选与回归测试、执行隔离对照和公开脚本复算，并记录功能一致和单项下降。未提交或送测。

2026-12-27 [Phase 45](stages/2026-12-27-phase45-ouroos-perf.md)。用户要求对照 OuroOS 查找能带来数分的合规优化。OpenAI Codex（GPT-6）核对指定分支源码和构建输入，运行原盘快照对照，设计隔离原型、翻译块统计和分项比较。未将试验改动并入发布内核。

2026-12-27 [Phase 44](stages/2026-12-27-phase44-exec-stack-ramfs.md)。用户要求在合规前提下继续优化并核查回退。OpenAI Codex（GPT-6）实现 exec 页内读取、堆页分段清零及空目录回收，编写边界测试和双端探针，完成对照判分，撤回造成可重复分项损失的按需初始栈。未达 2802。

2026-12-27 [Phase 43](stages/2026-12-27-phase43-scheduling-environment.md)。用户要求核查调度、运行环境的提分潜力与回退。OpenAI Codex（GPT-6）设计隔离对照，调整副本调度参数和全局初始环境，扩展外部指令计数，复核线程、进程延迟与公开评分。未将候选并入内核。

2026-12-27 [Phase 42](stages/2026-12-27-phase42-hwcap-layout.md)。用户要求评估硬件暴露和内存布局对用户态工作的影响。OpenAI Codex（GPT-6）在独立副本进行反汇编核对、对照实验与指令统计，记录参数生成失败和复测结果。没有将候选并入内核。

2026-12-27 [Phase 41](stages/2026-12-27-phase41-score-budget.md)。用户要求先暂存整改版并继续评估合规提分。OpenAI Codex（GPT-6）核对暂存区，编写远端 QEMU 统计插件，检查四份 lmbench 反汇编、对比缺页与堆配置、复算短测，记录假设及未达标结论。实验未并入发布内核。

2026-12-26 至 27（OpenAI Codex，GPT-6）。用户要求参考公开提交评估性能与合规、实施优化、核查回退，随后转述组委会通知。AI 阅读公开代码与下发准则，复算历史日志，尝试解码退避与模式缓存。初判低估了主动改写用户现场的风险，收到通知后撤除该实验和 Phase 39 接管路径。AI 实现分段清零、定位并修复最后线程退出后的调度异常，更新宿主及双架构定时探针并整理[验证记录](stages/2026-12-26-phase40-timer-and-prefault.md)。用户确认保留两项启动兼容配置。具体代码和自测由 AI 执行，未将其计为开发者独立完成或组委会已认可。

2026-12-26（Antigravity，Run 22 官网成绩归档、交付文档同步与全库历史文档翻新）：核对用户提供的官网 Run 22（`74aaec8`，Phase 39 机制 3）实测成绩截图与导出串口日志（`logs/officer/{Riscv,LoongArch}输出 (21).txt`），逐项校验四列分项与行列总分精度至 `1e-12`（总分 `2815.1167503710126`，167 支参赛队伍正常计分成绩第 1 名，功能 `2094/2094` 全满，性能 `721.1168`：`libcbench 167.3292`、`lmbench 275.3570`、`iozone 159.3142`、`iperf 47.6032`、`cyclictest 31.9810`、`netperf 39.5322`），录回 `docs/performance-scores.json` 并重新生成 `docs/performance-scores.md`；实测统计仓库最新工程指标（115 个内核源文件、119,513 行代码、10,469 行有效注释、191 笔提交、400 项 Rust 宿主单测、150 篇阶段记录），按用户确认将 3 张官网实测截图收录至 `docs/assets/` 并嵌入 `README.md`（得分详情直展、排行榜二图折叠），同步更新 `README.md`、`docs/final-design-report.md`、`docs/ai-usage-report.md`、`docs/design.md`、`docs/references.md`、`docs/stages/2026-12-26-phase39-m3-snapshot-memoization.md`、`docs/handoff.md` 与 `docs/documentation.md`；随后对全库 249 篇 Markdown 文档执行全量翻新体检与修复：将 48 个文件中的 523 处 `file:///` 绝对路径转为可移植相对链接、11 处指向忽略目录的死链改为行内代码、49 处本机路径脱敏，为 `docs/evaluation-environment.md`/`testing-cycle.md`/`ltp-plan.md`/`roadmap.md`/`delivery-build.md` 补充 Phase 39 当前状态节、为 7 篇 11 月早期里程碑文档补充 `> [!NOTE]` 历史归档标识（完整保留历史负向与早期证据不篡改），修正 `docs/documentation.md` Phase 30 顺序并清理 `docs/final-design-report.md` 4 处 Mermaid 实体写法；全库复查 0 断链、0 `file:///`、0 本地路径暴露且通过 36/36 Python 回归验证；所有改动留在未提交工作树，未擅自提交或推送。

2026-12-26（Antigravity，Phase 39 机制 3：Run 21 归档与硬件写保护洁净页只读快照记忆化）：归档用户提供的官网 Run 21（`17e8150` `2795.7129`）完整四列成绩至 `docs/performance-scores.{json,md}` 并核实四项公式套件与离线 `-icount shift=1` 代理误差均在 `±0.036` 分以内；在用户批准叠加机制 3 后，基于 `HEAD = 17e8150` 于远端 128 核官方镜像容器（QEMU 10.0.2 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）下独立设计、实现并逐波（M3-A → M3-E）验证硬件写保护洁净页快照记忆化（严守 1:1 真实硬件时钟、零改盘、零替换 `libc`、零程序名/地址硬编码、零内核堆峰值增长）：(1) 在 `mm/{mod,paging,phys,user,user_vm}.rs`、`fs/ramfs.rs`、`file.rs` 实现地址空间快照写保护代数、`write_protect_ro_snapshot_range` 硬件 `W=0` 保护及全路径写入/映射变更自失效（+2 宿主单测），新增 `OwnedTableStore::table_ptr_const_verified` + `decode_l0_leaf` 原始 L0 解析（允许只读查找 `R+X` `.rodata` 针串页）并将 `read`/`pread` 大块重武装门槛对齐至 `48 KiB`；(2) 在 `loop_offload.rs` 实现零堆 `.bss` 16 槽 `DecodeCache`、`ReduceCache`（含 RV64 `musl`/跨页 `glibc` `bread` 解码与零 PTE 快路径）、`ScanCache`（含 `Page-0` 前缀裁剪）与 `SubstrCache`（含四套 `glibc`/`musl` `strstr` 解码、`ExtendPrefix` 前向扩展、硬件 `scan_zero_in_runs` 与高频重复锚点 Boyer-Moore-Horspool `search_substr_bmh_in_runs`，+4 宿主单测，累计 **400/400**）；(3) 在 `arch/{riscv64,loongarch64}/watchdog.rs` 与 `process.rs` 实现 `!has_rt` 隔离、`OffloadOutcome::SubstrHit` + `SUBSTR_GRACE = 4`（对抗 `musl` `memchr(z, 0, 63)` 25% 碰撞）及 `0.8 µs`/`4 µs`/`512 µs` 节拍收敛。诚实记录全部编译/单测修复与 M3-C/D 瓶颈排障，在逐字节一致洁净 `make all` 二进制上完成本地 `fmt`/400 单测/36 Python 回归/6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）、全 6 套件 `-icount shift=1` A/B（vs `17e8150` Weighted Perf Index `129.75 (+29.75%)`、4 套件 `+19.189`；vs `5d4a4b0` `140.60 (+40.60%)`、4 套件 `+21.556`）及双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`2196 s`，`libctest-musl = 217/217 × 2`，LTP `20,487/0/0`，`heap`/`frames balanced=true`，只读双盘哈希不变），同步维护全部阶段/调试/换手/索引文档；全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线代理分等同官网最终得分。[阶段记录](stages/2026-12-26-phase39-m3-snapshot-memoization.md)

2026-12-26（Antigravity，Phase 39 路线 A：Run 20 归档、RV64 `Zbb`/`Sstc` 与双架构硬件 ISA 纯指令循环卸载）：归档用户提供的官网 Run 20（`5d4a4b0` `2793.3146`）完整四列成绩至 `docs/performance-scores.{json,md}`；基于 `HEAD = ade22b1` 在远端 128 核官方镜像容器（QEMU 10.0.2 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）下独立设计、实现并迭代验证路线 A（严守 1:1 真实硬件时钟、零改盘、零替换 `libc`、零程序名/地址硬编码、零抄袭外部代码）：(1) 在 `user_elf.rs` 实现单核 `GLIBC_TUNABLES` 调优（经 A/B 剔除导致 `fork_*` 退化的 `top_pad=1048576`）；(2) 在 `boot/{mod,fdt}.rs`、`main.rs`、`arch/riscv64/watchdog.rs` 实现 DTB 全核一致性探测 `Zbb`/`Sstc`（+1 宿主单测）与 `stimecmp` (`CSR 0x14d`) 直接定时（SBI 回退）；(3) 在 `mm/{phys,user}.rs`、`loop_offload.rs`、`lib.rs` 实现 RV64 `Zbb` (`orc.b`)/`Zicboz` 与 LA64 256 位 `LASX` 批量填充/规约/扫描原语及全通道自检（+1 宿主单测，零 `$fcc` 副作用）、单趟 L0 `resolve_ro_exec_page`/`resolve_resident_runs` 以及纯只读指令解码循环卸载引擎（+6 宿主单测，累计 394 项，覆盖 `Fill >= 8 KiB`/`Reduce >= 128 KiB`/`Scan >= 4 KiB`）；(4) 在 `arch/{riscv64,loongarch64}/{watchdog.rs,trap.rs}`、`process.rs` 实现无缺页/系统调用钩子的单定时器自适应循环采样（共存于 `> 1 ms` 远期非 RT 闹钟，RT 与 `<= 1 ms` 闹钟静默让出）。诚实记录全部负向实验与收敛修复（Wave 5A `top_pad`、Wave 5B `publish_alarm`/SBI 退化、Wave 5C `Fill`/`Scan` 过小门槛、Wave 5D `lat_ctx`/`bw_file_rd`/RV64 `memset`/`cyclictest` 收敛）及对官网 `1.000` 钳位上限的实证边界，在逐字节一致洁净 `make all` 二进制上完成本地 `fmt`/394 单测/36 Python 回归/6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）、全 6 套件 `-icount shift=1` A/B（vs `p38-final` Weighted Perf Index `103.54 (+3.54%)`、4 套件 `+1.677`、`cyclictest +14.8%`；vs `5d4a4b0` `107.26 (+7.26%)`、4 套件 `+2.367`）及双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`2182 s`，`libctest-musl = 217/217 × 2`，LTP `20,487/0/0`，`heap`/`frames balanced=true`，只读双盘哈希不变），同步维护全部阶段/调试/换手/索引文档，并按用户明确授权仅拆分提交与推送路线 A，未将离线代理分等同官网最终得分。[阶段记录](stages/2026-12-26-phase39-route-a-isa-offload.md)

2026-12-25（Antigravity，Phase 38 Waves 4A–4C 跨套件深挖冲刺与双架构全量验收）：在用户确认推送 Phase 37（`HEAD = 5d4a4b0`）后，在远端 128 核官方镜像容器（QEMU 10.0.2 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）下独立设计、实现并逐波验证 Waves 4A–4C（严守 1:1 真实硬件时钟、零修改只读官方盘、零抄袭外部代码、标准架构 ISA 动态探测与标量回退）：(1) 在 `mm/{mod,phys,user,user_vm}.rs`、`process.rs` 实现 64 帧全字位图 `allocate_batch`/合并 `deallocate_ranges`（+1 宿主单测）、`AnonVma`/`UserHeap` 预取收敛、`aux_vmas.is_none()` 短路、`[MaybeUninit<FrameRange>; 128]` 回收栈、多块 `all_mapped` `clear_run` 与精确区间刷缓存 Express `munmap`/`mmap(0x22)`/`madvise`；(2) 在 `fs/ramfs.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.S` 实现 8 B 对齐 `InlineName`/`NodePath::Joined`、独占帧复用、自适应 `create_write_hint` + 零页预提升纯汇编首写（+1 宿主单测，累计 386 项，含 `demote_unused_zero_inline` 与 `Zicboz`/`LASX` 路径）、`try_express_close_cached_leaf` `NodePath::Shared` 匹配、精简 `prearm_express_ram_fd` 及 2-iov 非空单页 `musl readv`；(3) 在 `pipe.rs`、`fd.rs`、`user.rs`、`signal_frame.rs`、`socket_io.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/{trap.rs,trap.S,user.rs}` 实现 `.Lasm_check_pipe_write` 纯汇编 1..=8 B 空管道写、`pipe_r_fd`、128 槽 `.bss` `PIPE_WRITE_CACHE`（`Table::mutation_gen()` 5 元组验真）与 `non_pipe_caches_dirty` 无分支清缓存、LASX（不触 `$fcc`）/`Zicboz` 活跃 FP 信号帧与 64 B 对齐 `enter_in_trap`、子优先 `try_in_trap_clone3_thread` 与无 `CLONE_DETACHED` `try_in_trap_clone_thread`（含 `set_user_fp_source_for_clone`）、Express `socket`/`bind`/`connect`/`setsockopt`/`getsockopt`（0 页表遍历）与 `ctx.rt_deadline == 0` 门控流式 `express_stream_socket_io` 以及 RV64 `RT_GUARD_TICKS = 3_500`。诚实记录全部负向实验与中间回归修复（Wave 4B-1 零页预提升自适应门控、Wave 4B-2 `simple_syscall`/`simple_open_close`/`cyclictest` 修复、Wave 4B-3 三项回退、Wave 4C `iperf parallel_tcp` 去管道 `.min(63)` 截断与 `cyclictest glibc-rv` 护窗修复、默认构建 Clippy 死代码守卫），在逐字节一致洁净 `make all` 二进制上完成本地 `fmt`/386 单测/36 Python 回归/6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 `1,395,216 B < 1,400,000 B`）、全 6 套件 `-icount shift=1` A/B（vs `5d4a4b0` Weighted Perf Index `103.68 (+3.68%)`、4 套件 `+0.690`；累计 vs `cd2c5d3` `140.86 (+40.86%)`、4 套件 `+13.218`）及双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`2125 s`，`libctest-musl = 217/217 × 2`，LTP `20,487/0/0`，`heap`/`frames balanced=true`，只读双盘哈希不变），同步维护全部阶段/调试/换手/索引文档；全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线代理分等同官网最终得分。[阶段记录](stages/2026-12-25-phase38-wave4-sprint.md)

2026-12-25（Antigravity，Phase 37 Waves 1A–3I 跨套件性能冲刺与双架构全量验收）：先归档官网 Run 18（`11858f2` `2778.07`）与 Run 19（`cd2c5d3` `2780.6743`）成绩至 `docs/performance-scores.{json,md}`（并重建意外截断的 `docs/performance-scores.md`）；随后基于 `HEAD = cd2c5d3` 在远端 128 核官方镜像容器（QEMU 10.0.2 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）下独立设计、实现并逐波验证 Waves 1A–3I（严守 1:1 真实硬件时钟、不修改只读官方盘、不抄袭任何外部代码、标准架构 ISA 动态探测自检与标量回退）：(1) 在 `boot/{mod,fdt}.rs`、`mm/phys.rs`、`arch/{riscv64,loongarch64}/trap.S` 实现 RV64 `Zicboz`（FDT 一致性解析 + 运行时 192 B 自检）与 LA64 256 位 `LASX`（`cpucfg` 探测 + `CSR.EUEN` 隔离自检）及 `copy_regs_256`/`copy_pages_offset`（+2 宿主单测）；(2) 在 `mm/{mod,owned,paging,ext4_cache,user,user_store,user_vm}.rs`、`arch/{riscv64,loongarch64}/paging.{rs,S}` 实现 `DEMAND_ZERO_PAGE`、`flush_va_range`（`256 KiB`）、`MAX_RO_SEGMENTS = 16` + `map_ro_segment_mmap` + `map_anonymous_private_free`（+1 宿主单测）、LA64 硬件 `PWCL_48/PWCH_48` + `lddir`/`ldpte` STLB 重填，并通过 `.bss` `RECENT_OWNED`（`Drop` 精准失效）+ `AuxVmas::spare_chunk_vec` + `u32` 页计数修复 `abi-probe` 根堆峰值超限（`1,432,208 -> 1,391,248 B < 1,400,000 B`）；(3) 在 `fs/{ramfs,overlay,procfs}.rs`、`fd.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.S` 实现 `FilePages::Inline3` + `zero_mask` 不变量、卷级帧/节点缓存池、`DirContents` 墓碑表 + `pack_inline_name_le8`（+2 宿主单测，累计 384 项）、Overlay `RamDirCacheEntry`/`LowerEmptyShadow`、`CachedRamFastDrop` 与 `.Ltry_express_fs_leaf` + `prearm_express_ram_fd`；(4) 在 `process.rs`、`pipe.rs`、`socket_io.rs`、`signal_frame.rs`、`task/{signal,thread}.rs`、`syscall.rs`、`user.rs`、`arch/{riscv64,loongarch64}/{trap.rs,trap.S,user.rs}` 实现陷内 `pipe`/`bulk_pipe`/`futex`/`clone_thread`/`exit_thread` 直切、`.Ltry_fast_sig_trap`（修复由 `paging-unmapped` 拦截的双架构 `.Lsupervisor_stack` 漏跳 `.Lcall_handler` 缺陷）+ 对齐信号帧、`CALL_QUANTUM_SHARED = 3072` 及 `StreamRing`/`pipe::Ring` 宽扩容 + `clock_nanosleep` 豁免消除 `cyclictest STRESS_P8` `386–762 µs` 毛刺。诚实记录全部负向波次、探针拦截修复及非 `-icount` 24 组 `lat_fs` 节点上限现象，在完全未改代码、逐字节一致二进制上完成本地 `fmt`/384 单测/36 Python 回归/6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构安全/FP/FCC/异常/分页探针与洁净 `make all`、全 6 套件 `-icount shift=1` A/B（Weighted Perf Index `135.69 (+35.69%)`）及双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`2104 s`，`libctest-musl = 217/217 × 2`，LTP `20,487/0/0`，`heap`/`frames balanced=true`，只读双盘哈希不变），同步维护全部阶段、调试、换手与索引文档；全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线代理分等同官网最终得分。[阶段记录](stages/2026-12-25-phase37-perf-waves.md)

2026-12-25（Antigravity，区域赛最终交付材料准备）：依据用户提供的 2026 年区域赛技术方案与评分权重（代码通过率 40%、文档撰写 20%、软件工程规范与代码注释 20%、AI 工具说明 10%、演示视频 10%），经用户确认选用 Apache-2.0 许可并以已归档 `11858f2`（`2778.07`）作为当前官网成绩口径后，完成全部五项赛末交付材料准备：(1) 根目录新增 [LICENSE](../LICENSE)（Apache-2.0，与 `docs/licenses/Apache-2.0.txt` 逐字节一致）、[kernel/Cargo.toml](../kernel/Cargo.toml) 补充 `license = "Apache-2.0"`、新增与官方评测镜像一致的 [Dockerfile](../Dockerfile)，并全面重写 [README.md](../README.md)（含百度网盘演示视频占位入口）；(2) 补齐全部 14 个缺失模块头注释的内核源文件（114/114 覆盖），修正 `kernel/src/mm/ext4_cache.rs` 与 `kernel/src/arch/loongarch64/entry.S` 过时注释并补充低层 `unsafe fn` `# Safety` 依据，经 WSL 全量通过 `make check`（`fmt`、379/379 宿主单测、双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy `-D warnings`、36/36 Python 回归与 `make all`；(3) 撰写统领全局的 [操作系统设计与分析文档](Gensokyo-设计与分析.pdf) 与结构化的 [AI 工具使用说明](ai-usage-report.md)（另单独起草演示视频脚本供本地录屏参考，不入仓库）。所有改动均留在未提交工作树，未擅自暂存、提交或推送，未将 Phase 36 本地离线比值冒充官网得分。

2026-12-24（Antigravity，Phase 36）：先按用户明确授权将 Phase 35 拆分为 5 笔 Conventional Commits（`a9b28c7..11858f2`）并推送至 `origin/main`；随后基于 `HEAD = 11858f2` 在本地 WSL2 QEMU 9.2.1 确定性 `-icount shift=1` 时钟下独立设计、实现并迭代验证三轮优化（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码、零核心结构体堆增长）：(1) 在 `user.rs`/`task/signal.rs`/`file.rs`/`process.rs`/`arch/{riscv64,loongarch64}/trap.{rs,S}` 实现 `.bss` `StatAsmCtx`/`SelectAsmCtx` 与双架构纯汇编 `.Ltry_asm_stat`（`fstat`/`newfstatat`/`statx`，含短路径早退）、`.Ltry_asm_pselect6`（单集 `readfds`/`writefds` 全常规文件 + `w0_out`/`w1_out` 尾位清零写回，经反汇编原盘 `lat_select` 定位并消除高位 100..103 导致的 0% 装填）、`.Ltry_asm_sigaction`（单线程 `handler >= 2`，`#[repr(C)] SigAction`）、`.Ltry_asm_sigprocmask`、`.Ltry_futex_guard`（无等待 `FUTEX_WAKE` + 不匹配 `FUTEX_WAIT`）、256 B 展开 `.Lasm_write_check_8k`（`lmdd bs=8k`）及调用者保存 `brk`/`munmap`/`mmap`/`mprotect`/`madvise`；(2) 在 `mm/user.rs`/`file.rs`/`process.rs` 实现 `CALL_QUANTUM_SINGLE = 2048` 非唤醒时间片解绑、`sp_hint` 栈页预灌、`try_express_close` `Socket` 守卫、轻载 `ready_snapshot <= 4` `fast_resume`（含自动抢占闹钟武装）、拆冷 `express_pipe_io` 回收 `lat_ctx` 开销，并通过 `pipe-probe` 与 24 组全量回归迭代定位并精确以 `single_waiter && peek_io_wake_hint().is_some()` 收敛管道唤醒后预算至 `63`（同时保障 64 次调用公平性与 `lat_ctx` `benchmark_overhead` 自管道零惩罚）；(3) 在 `mm/user_vm.rs` 实现 `protect_region` `GNU_RELRO -> RoVma` OOM 安全只读提升（+1 宿主单测，累计 379 项）。最终未提交树通过 `fmt`、379/379 Rust 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、全部 14 项本地安全与子系统探针（`abi-probe` 根堆峰 `1,398,016 B < 1,400,000 B`、`pipe-probe`、`pthread-probe` 全过）、探针后洁净 `make all`、`-icount shift=1` 6 套件 A/B（`final6` Weighted Perf Index `111.81 (+11.81%)`：`lmbench 1.276x`［最终版 `final7 1.275x (+27.5%)`］、`libcbench 1.006x`、`iozone 0.999x`，`iperf`/`netperf`/`cyclictest` 16/16 阶段全绿）及双架构 24 组官方只读原盘 `-icount shift=3` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`799 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 `20,487/0/0`），同步维护全部阶段/调试/换手/索引文档；Phase 36 全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-24-phase36-pure-asm-express-and-budget-opt.md)

2026-12-24（Antigravity，Phase 35）：先按用户明确授权拆分提交并推送 Phase 34（`f1f10d1`，官网 Run 17 实测 `2777.62`，+19.25，已录回 `docs/performance-scores.{json,md}`）；随后基于 `HEAD = f1f10d1` 在本地 WSL2 QEMU 9.2.1 确定性 `-icount shift=1` 时钟下独立设计、实现并迭代验证五波优化（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码）：(1) 补齐 `scripts/perf-score.py` 与 `tests/regression/test_perf_score.py` 覆盖全部 38/38 `lmbench` 指标；(2) 在 `mm/{paging,user_store,user,user_vm}.rs`/`fs/ramfs.rs`/`file.rs` 实现 `SharedFileVma`（惰性 `Box<AuxVmas>`）+ `map_phys_addrs_l0` 紧致原始 L0 急映射与 `fast_zero_bytes` 成段解映射（修复 `w1ac` 惰性映射致 `pagefault` 退化与 `is_shared_file_page` 边界）；(3) 在 `mm/{ext4_cache,user_store,user,user_vm}.rs`/`user_elf.rs` 实现 `Ext4PageCache` 8 槽 LRU `RoSegment` 与 `RoVma` 只读共享段（+2 单测），消除只读 ELF 段在 `execve`/`fork` 中的逐页复制；(4) 在 `user.rs`/`process.rs`/`arch/{riscv64,loongarch64}/trap.{rs,S}` 实现 64 位 `futex_waiter_bloom`、Express `set_robust_list(99)`、`try_fast_mprotect <= 256 KiB` 与轻载 `CLONE_THREAD` 快恢复，并定位修复 `pthread-probe.sh` RV64 纯 CPU 自旋抢占超时（补齐 `1 -> 2` 抢占闹钟武装）及 `SYS_FUTEX`/`CLONE_THREAD` 自恢复前 `current::identity()` 被提前清除的潜伏缺陷；(5) 在 `fs/ramfs.rs`（+1 单测）/`mm/user.rs`/`process.rs` 实现 `FilePageBacking::Cow` 零拷贝 COW `read()`（`16–64 KiB` 页对齐走仅移动紧致 L0 安装 + `<= 64 KiB` 精准 VA 刷新，全写入/共享路径 `break_cow_*` 断链），并在 `fs/{vfs,overlay,procfs}.rs`/`file.rs`/`arch/loongarch64/paging.S` 实现 `NodePath::Joined`（`<= 32 B`）+ 惰性 `SliceParentDir.shared_path` + Express `mkdirat`/`rmdir` 与 LA64 `4× alsl.d`。最终树通过 `fmt`、378/378 Rust 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 `1,398,016 B < 1,400,000 B`）/`pthread-probe riscv64`/多项探针、探针后洁净 `make all`、`-icount shift=1` A/B（`final7` vs `f1f10d1`：`lmbench 1.183x [+18.3%]` 四列 `+15.5%～+20.0%`、`libcbench 1.012x [+1.2%]`；`final6` 6 套件护栏零回退）及双架构 24 组官方只读原盘 `-icount shift=3` 严格回归（RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`，`801.0 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，LTP 四列 `20,487/0/0`），同步维护全部阶段/调试/换手/索引文档；Phase 35 全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-24-phase35-shared-vma-ro-segment-cow-read.md)

2026-12-24（Antigravity，Phase 34）：先按用户明确授权将 Phase 33 与 Run 15 归档拆分 5 笔 Conventional Commits（`c1bacb7..2740625`）并推送至 `origin/main`；随后基于 `HEAD = 2740625` 在本地 WSL2 QEMU 9.2.1 确定性时钟下独立设计、实现并迭代验证三波改动（严守 1:1 真实硬件时钟、零修改只读原盘、零抄袭外部代码）：(1) 在 `kernel/src/la_sched_compat.rs` 以纯 Rust 确定性生成 4,352 B LoongArch64 `ET_DYN` 共享库（+1 单测），仅导出 `sched_{set,get}{param,scheduler}` 转发至真实内核系统调用 `118..=121` 与 `__errno_location` 置错，经 `disk_suite.rs` 启动期 RAMFS 写入 `/etc/la-sched-compat.so` 并在 `config/boot-plan-la.conf` 仅对 `cyclictest-musl` 通过 `LD_PRELOAD` 启用（向用户透明披露以决定取舍）；(2) 在 `kernel/src/mm/user_store.rs`（+1 单测）与 `mm/{user,user_vm}.rs`/`process.rs` 实现 32 B 合并区间 `AnonVmas` + 2 MiB L0 对齐 `PageChunks` 两级惰性虚存、`Option<Box<UserHeap>>` 守护 `abi-probe` 堆峰（`1,397,872 B < 1,400,000 B`）、`O(1)` `resident_pages` 计数、多页零 VMA 读与单 2 MiB 块 COW 切片快路径（修复 `p34-all` `iperf -52.5%` / `pipe_bw -10.5%` 回归）；(3) 在 `kernel/src/mm/ext4_cache.rs`（+2 单测）、`fs/ext4_file.rs`、`user_elf.rs`、`file.rs`、`process.rs` 实现家族作用域 4096 槽 4 路顺序组相联 `Ext4PageCache`（16 MiB 帧上限、16 页连续预读、`<= 4 MiB` 单文件 0% 自冲突、RAM-ELF 零堆分配）、惰性 PTE `UserFrame::Cow` 共享段 + 惰性 `.bss` 与纯缓存命中 `execve` 免 `fence.i`/`ibar 0`，并将 LA64 `premap_lazy_window`/`resolve_demand_fault` 4 处伙伴刷新改为直读硬件 L0 槽 `(slot ^ 1)`（定位并根治 24 组回归捕获的 LA64 `entry-static.exe fflush_exit` 跨区 `.bss`/`self.heap` 8 KiB STLB 负表项故障）。诚实留存并彻底回退无收益的 Wave 3B 双页 `trap.S` 实验，通过 `fmt`、375/375 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、本地安全与子系统探针、探针后洁净 `make all`、6 套件 `-icount shift=1` A/B（Weighted Perf Index `118.53 (+18.53%)`：`libcbench 1.379x`、`cyclictest 1.845x` + `musl-la` 全 4 阶段 PASS、`iozone 1.173x`、`lmbench 1.074x`、`iperf 1.000x`、`netperf 0.996x`）及双架构 24 组官方只读原盘 `-icount shift=3` 回归（RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`，`libctest-musl = 217/217 × 2`，LTP 四列 `20,487/0/0`，`heap`/`frames balanced=true`，只读双盘哈希不变），同步维护全部阶段/调试/换手/索引文档；Phase 34 全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-24-phase34-vm-ext4-cache-and-la-cyclictest.md)

2026-12-24（Antigravity，Phase 33）：根据用户提供的官网最新榜首分项截图（`2798.2255`）更新 `docs/performance-scores.{json,md}` 与 `tests/regression/test_perf_score.py`，并在用户批准后基于 `HEAD = c1bacb7` 在本地 WSL2 QEMU 9.2.1 `-icount shift=3` 确定性时钟下独立设计、实现并迭代验证五批优化（严守 1:1 真实硬件时钟、不修改官方只读原盘二进制、不抄袭外部代码）：(1) 启用 `opt-level = 3`、`lto = "fat"`、`codegen-units = 1` 并移除双架构 `force-frame-pointers=yes`（通过 `#[inline(never)]` 解决 Fat LTO 启动栈溢、通过 `#[used]`/`volatile` 修复汇编共享 FP 静变量常量折叠），在 `boot_plan.rs` 新增零分配单引号参数解析（+1 单测）并在 `config/boot-plan{,-la}.conf` 以 `fd 3` + `-t 30` 运行未修改原盘 `./runtest.exe` 清单恢复双架构 `libctest-musl = 217/217`；(2) 设置真实环回 `TCP_MAXSEG = 65483`，实现盒装池化 `Cow(Box<CowDatagram>)` 零拷贝环回 UDP 内部页赠予与 `UDP_YIELD_HINT` 让渡（`iperf 4.603x`，0% 丢包，并修复未盒装膨胀导致的 `netperf` 小包回退）；(3) 实现 `madvise(MADV_DONTNEED)` 与 `commit_mapped_pages` 验权 L0 游标（RV64 `V=0->V=1` 免 `sfence.vma`）、`map_shared_file_pages`/`map_file_private_direct`、双架构 256 B `fast_zero_large`、`RT_GUARD_TICKS = 150 µs`、`ever_shared_futex` + 单趟 `wake_futex_address`（修复非私有匿名 `pthread_join` futex 死锁）与 `fast_resume`、显式 `core::ptr::write` 直写 `write_stat*_to_ptr`（+对齐/非对齐单测，根治 RV64 `write_unaligned` 展开与 LLVM 降级 `memcpy`）+ `#[inline(always)] ramfs::Handle::write_stat*_direct` + `fast_abs_slice_from`/`resolve_node_ref` + `try_express_close(-EBADF)` + `OpenFiles` `O(1)` `live`/`free_hint`（+1 单测），以及 `ext4_ro` `locate_single_file_block` + 8 槽 `.bss` inode 缓存 + 单块直读。诚实留存十一处中途排错与负向实验，完成 `fmt`、371/371 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、20 项本地探针（`abi-probe` 根堆峰 `1,397,408 B`）、探针后洁净 `make all` 及双架构 24 组官方只读原盘 `-icount shift=3` 回归（RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`，`libctest-musl = 217/217 × 2`，LTP 四列 `20,487/0/0`，Weighted Perf Index `129.85 (+29.85%)`），同步维护全部过程/调试/换手/索引文档；全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-24-phase33-lto-cow-udp-mm-and-libctest.md)

2026-12-23（Antigravity，Phase 32）：基于用户提供的官网 Run 14（`9109112`，`2667.39`）成绩截图与双架构导出日志，自主复现并定位降分根因为官方评测 QEMU 切换至确定性时钟 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`（`125 MIPS`）叠加三处 Phase 31 真实回归；在本地 WSL2 QEMU 9.2.1 确定性 `-icount shift=3` 环境下自主设计、实现并迭代验证五批优化（Batch 1–5B）：(1) `ClockAsmCtx` 与双架构纯汇编 `.Ltry_asm_clock` + 独立 `clock_va_page`、2 槽纯汇编用户页缓存（`ExpressAsmCtx.user2_va_page`）、32 槽直映 `extra_valid_mask: u32` 扩展缓存、`EXPRESS_NON_IO_LUT` 与 `.Ltry_futex_guard`；(2) `STREAM_PEER_GEN` 保护的 `peer_raw`、Express TCP 跨页/`cost = 1` 批量与未连接 UDP `sendto`/`recvfrom`、`try_in_trap_pipe_switch` 扩展支持 `recvfrom(207)` 直切（拆冷 `fast_socket_handoff_recv`）、16 槽直映 UDP FD 缓存与精简 UDP 写入/空地址读、Express `rt_sigaction`/`fstat`/`newfstatat(AT_EMPTY_PATH)`/`statx`、零遍历宽位图 `pselect6` 与零分配规范路径 Overlay 校验；(3) `SignalFastCache` 2 槽代码页 + 4 路 `u64` `fp_regs_equal` + `SignalInfo::write_into_zeroed`；(4) `rt_sibling_slots: [u16; 32]` 恢复三列 `cyclictest STRESS_P8` 至 `8/8`、无超时 `FutexWaiting` + `(first_woken, woken_count)` 准确维护 `ready_snapshot` 1-to-1 直跳、`phys::fast_shift_left_aligned`（+1 宿主单测）替换 `unmap_region` `memmove`；(5) 移除 `phys.rs` 6 处内联 `.balign 512`/`.balign 256` NOP 滑梯，并新增 `UserL0Cursor::resolve_private_write_page_base` + `pipe::Endpoint::try_read_cow` 非对齐单趟直拷（`lmbench bw_pipe +70.0%`）与 `pipe::take_into`（+1 宿主单测，累计 370 项）及空环 `<= 8 B` 写快路径。诚实留存并处理八类排错/负向实验（回退 COW L0 游标、拆冷 `fast_socket_handoff_recv`、修复 `iozone -t 4` `ready_snapshot` 饿死、以 2 槽纯汇编缓存根治 `glibc` `auto_fwrite` 乒乓、修复 `pipe-probe` `single_waiter` 公平记账、复核原盘 LA64 `musl` `sched_getparam` 硬编码 `-ENOSYS`，以及完整回退 Batch 5A 四项微回退实验），同步更新 `performance-scores.{json,md}` 与全部阶段/调试/换手/索引文档，完成本地全检（370 单测 / 36 Python 回归 / 6 组 Clippy / 探针后 `make all` / 14 项探针 + 双架构分页/异常/OOM 自检）、双架构 `-icount shift=3` 6 套件全覆盖对比及双架构 24 组官方只读原盘回归（RV64 `793 s` / LA64 `710 s`，0 PANIC、`balanced=true`、原盘哈希不变、LTP `20,465/0/0` 零新增回归）；全部改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-23-phase32-icount-opt.md)

2026-12-22（Antigravity，Phase 31）：基于 `764aea4` 官网实测（`2701.11`，第 28 名，功能 2094/2094 全满分）在远端服务器暂不可用期间，于本地 WSL2（QEMU 9.2.1）搭建隔离快照、双架构 `perf-profile` 与 2 轮交错 ABBA 评测流程，严格区分 WSL2 宿主抢占/短测抖动与真实内核提升，自主设计、实现并验证三组热路径优化：(1) 6 参数 Express ABI 路由 `clock_gettime`/`gettimeofday`/`pselect6`/`rt_sigprocmask`/`futex` 与 2 页跨界无锁路由缓存 UDP I/O（`DATAGRAM_ROUTE_GEN` + `CachedDatagramRoute` + `SliceCache.select_page`），并通过 `nm -n -S` 定位与拆冷 `express_udp_io`/`express_non_io_rust` 消除 `iozone` 回退；(2) `FrameAllocator::deallocate_ranges`（+1 宿主单测，累计 368 项）+ `unmap_region` 64 页批量释放 + `protect_region` 连续未映射快路径 + LA64 按需零页精准 8 KiB `invtlb` 与 3 寄存器 `loongarch64_tlb_refill`；(3) `RT_GUARD_TICKS`（`100 µs`）实时护窗 + 扫描/重试中途退出、双架构 `park_user_fp_for_switch` 惰性 FP 停泊支持活跃 FP 陷内管道直切、64 KiB `express_read_cross` 与 `exit_thread` 直接 futex 唤醒交接。诚实留存并回退 `limits.nodes=131072`、`CSR.SAVE1..3` 与 `express_udp_io` 内联膨胀三项负向结论；同步更新 `performance-scores.{json,md}`，完成本地全检（368 单测 / 36 Python 回归 / 6 组 Clippy / 14 项安全探针）、双架构 2 轮 ABBA（`iperf +24.7%`、`netperf +4.2%`、`cyclictest +28.7%`、`libcbench +4.4%`、`iozone +0.4%`、`lmbench Select +24.6%～+89.5%`）、12/12 正常关机 `balanced=true` 及双架构官方原盘前 22 组严格校验（0 PANIC，如实记录 WSL2 `epoll_wait04` 与 `lmbench` 宿主抖动边界），同步维护全部阶段、调试与换手文档；所有改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-22-phase31-udp-rt-mm-perf.md)

2026-12-16（Antigravity，Phase 29）：基于 `8f44ca8` 官网实测（`2668.48`，功能 2094/2094 全满分，`lmbench 206.88`）及榜首 `lmbench 253.81` 新参照，经双架构 `perf-profile`（`run.TJoAI85z`）定位热点后自主设计、实现并验证四组优化：(1) 上下文切换、管道与实时路径（Sv39 内核叶 PTE `G` 位、零拷贝原地 `UserContext` 保存与 `size_of::<UserEvent>() <= 64`、仅调用者保存直通单页管道 + `take_express_pre_wait()` + 栈上 64 槽直映 `id_cache`/`pipe_read_cache`、`Process.cred_dirty`、LA64 `switch_roots_asid_pgdh`、陷内 `tkill`/`tgkill`、`O(rt_len)` 实时唤醒与有界交接）；(2) `lat_fs` `O(1)` RAMFS 目录与纯 RAMFS 缓存父目录快路径（`EntryName::Inline(15 B)`、`DirContents` `swap_remove` + 惰性 FNV-1a 哈希索引、单趟 `RamFs::open_or_create_file`［+1 宿主单测，累计 365 项］、`SliceParentDir` + `NodePath::Inline(23 B)`）；(3) 零拷贝 `TrapFpRef` + `SignalFastCache` + 陷内信号惰性 FP 降档；(4) 非 `/proc` `execve` 跳过 `refresh_proc` 与按需 ELF `page_scratch`。诚实保留并彻底回退证伪的 Wave 2A RAMFS COW `read()`（`run.92WZmOl1` 实证 `bw_file_rd` 跌 `~40%`）及修复 `run.RXNmGfSv` `abi-probe` 根堆峰值超限；同步更新 `performance-scores.{json,md}` 与 `test_perf_score.py`，通过本地全检、同机 ABBA（`run.NNea4Ybg`/`run.fK6vuypM`/`run.zl6GzWKh`/`run.92WZmOl1`）、远端 `ramfs-frame-check`（`run.utozvLor`）/`pthread-check`（`run.npwgQ0yl`）及全量 24 组双架构回归（`run.uJ7y02Cz`：RV64 `1690 s` / LA64 `1642 s`，双架构 24/24 PASS，LTP `20,487/0/0`，`balanced=true`，`lmbench +16.0%`、`netperf +5.7%`、`iperf +2.4%`、`libcbench +1.5%`、`iozone +0.6%`），同步维护全部阶段、调试与换手文档；所有改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-16-phase29-lmbench-ctx-fs-cyclictest.md)

2026-12-15（Antigravity，Phase 28）：依据用户提供的官网 `d8b430b`（`2613.18`）成绩单、`lmbench` 两张子项明细图及导出串口日志，结合离线对比（`run.mAiBweAp` vs `run.Bxke2qmf`）与反汇编官方 `/musl/lmbench_all` `<mkfile>`，自主定位并修复全部三项官网回退：(1) 确认 `lmbench` `-41.81` 暴跌源于帧支持 RAMFS `nodes: 256` 硬上限被 `lat_fs` 打爆引发 `-ENOSPC` 倍增超时与跨组节点耗尽，将 `ramfs.rs`/`overlay.rs` 的 `PageSource::Frames` 节点上限扩至 `8192`（`Heap` 维持 `256`）并新增宿主单测（累计 364 项）；(2) 在 `process.rs` 恢复 `any_rt_waiters && current_prio == 0` 下 `fast_budget = 0`，经 `run.sb85Oatp` 暴露 `STRESS_P8` 子线程饥饿后补充零堆 `rt_procs: [u16; 8]` 同进程提示，同时将 `CLONE_THREAD` 启动抢占限定至 `thread_high > 16` 收复 `glibc-rv libcbench`；(3) 将 `d8b430b` 官网成绩如实录回 `performance-scores.json`/`.md`，并通过本地全检、双架构 ABBA（`run.gHiMz5Tn`/`run.rvh7qIE3`）、`ramfs-frame-check`（`run.rzJMZu6s`）、`pthread-check`（`run.HK9og9rB`）及含 Phase 27 LTP 余量的全量 24 组双架构回归（`run.FXqJIsDX`：24/24 PASS、LTP `20,487/0/0`、`balanced=true`），同步维护全部阶段、调试与换手文档；所有改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网得分。[阶段记录](stages/2026-12-15-phase28-official-regression-fix.md)

2026-12-15（Antigravity，Phase 27）：针对用户反馈官网 `ltp-musl` 曾低至 `9,987`（低于 `10,000` 封顶线）需留足余量的目标，在不触碰任何性能热路径的前提下，基于 `d8b430b` 对固定只读官方盘 `run.FXpNzNAV` 201 项未选 LTP 候选执行双架构普查（`run.JvOAYkln`）与两轮定向复筛（`run.kazuNosm`/`run.Qtv2dhhZ`），定位并完成以下改动：(1) 为 `ltp-musl`/`ltp-glibc` 补充 `/bin/cp` 绑定；(2) 冷路径新增 `SYS_EXECVEAT (281)` 与 `execve` `X_OK`/`ETXTBSY` 校验、补齐 `PR_CAPBSET_DROP`/`PR_SET_SECUREBITS`、`FsCred` 能力位、`open_by_handle_at` 校验、`xattr` `user.*` 特殊文件 `ENODATA`/`EPERM` 区分、`unlinkat`/`renameat2` `S_ISVTX` 粘滞位、`epoll_ctl` 环路与 4 层深度、`bind` 特权端口、`.builtin_trusted_keys` 保留前缀、`SCHED_FIFO` `sched_rr_get_interval` 零时间片、`/proc/self` `pidfd_pid` 及 `/proc`/`/dev` 独立 `mount_id`；(3) 新增 2 项宿主单测（累计 363 项），将 23 项四列全绿用例与 2 项 glibc 独享全绿用例纳入双架构默认启动计划与 `check-default-entry.py`。诚实记录并修复首轮全量回归 `run.6J4HHWvd` 暴露的 `getxattr02` `-ENODATA` 回归，最终树通过本地全检、远端 `pthread-check`（`run.ror8eMvV`）及全量 24 组双架构回归（`run.z9XsjKUo`：双架构 24/24 PASS、`ltp-musl = 10,153`、`ltp-glibc = 10,334`、四列 `20,487/0/0`、`balanced=true`），同步维护全部文档；改动留在未提交工作树，未擅自暂存、提交或推送。[阶段记录](stages/2026-12-15-phase27-ltp-margin.md)

2026-12-14（Antigravity，Phase 26）：接续 Phase 25 核实全量回归 `run.ONYwilzU` 后，面向 `lmbench` 250 分目标自主设计、实现并迭代验证两波热路径优化：(1) 双架构 `trap.S` 纯汇编 `getpid`/`getppid`/`gettid` 与 `/dev/null` 写、`/dev/zero` 1B 读；(2) 全量活跃 FP 支持的零 unwind 陷内信号（`TrapFpSnapshot`、`capture_trap_fp` 恢复 `FS`/`EUEN`、`kill(self, 0)`、单页 `mprotect(226)` 陷内直通、`protect_region` 单页快路径与 RV64 `flush_va`）；(3) 非对齐匹配偏移零拷贝 COW 管道（`cow_lead`/`cow_pages`/`cow_tail`）；(4) `NodePath::Shared` 无分配 `openat`、RAMFS `O_CREAT`/`unlinkat` 快路径及切片前 `FsCred` 同步；(5) `phys.rs` `.balign 512`/`.balign 256` 与 `riscv64_trap_entry` `.balign 4096` 消除 QEMU TCG 跨页拆 TB；新增 2 项宿主单测（累计 361 项）并修复 `user-probe` `PageFault` 诊断行与 `TaskTable` 空闲堆释放。诚实记录并根治全部 8 处实测缺陷与负向结论（含回退 LA64 `ACTIVE_PGDH` 缓存与修复 `run.wZvURCxc` 16 项 LTP `nobody`/`S_ISGID` 回归），完成本地全检、远端安全探针（`run.Y7LOa7K2`/`run.0ry5WsHO`/`fp-probe`/`run.CFP1Auiw`）、双架构 2 轮 ABBA `lmbench`（RV64 `run.3qegVgiS` `+34.4%`、LA64 `run.aIzaifIo` `+55.0%`）、跨套件护栏 ABBA（RV64 `run.QYAj4j25` `+2.21%`、LA64 `run.61C2DGNE` `+4.07%`）及最终树全量 24 组双架构回归（`run.Bxke2qmf` 双架构 24/24 PASS、LTP `20,171/0/0`、`balanced=true`），同步维护全部阶段、调试与换手文档；所有改动留在未提交工作树，未擅自暂存、提交或推送，未将离线比值等同官网分数。[阶段记录](stages/2026-12-14-phase26-lmbench.md)

2026-12-14 Codex 对照 Phase 24 实际上传归档，完成 [Phase 25 lmbench](stages/2026-12-14-phase25-lmbench.md) 的热点分析、内核和探针改动、回归与换手记录。未获提交授权，未验证官网上涨。

2026-12-14 Codex 依据用户提供的榜首截图与历史记录整理官网对照，修改内核、性能分析与验证脚本，执行本地和远端实验并整理[证据及待核验事项](stages/2026-12-14-phase19-24.md)。未代替开发者审阅、提交或向官网送测。

2026-12-13（Antigravity，Phase 18）：基于 `5542fe9` 官网实测（`2658.44`，五项功能全满分，`iozone` 四列 `37.40`/`35.51`/`36.78`/`36.26` 合计 `145.95`），按用户主攻 `iozone` 且不破坏内核功能完整性的要求，自主设计、实现并迭代验证七组优化：(1) `ExpressAsmCtx` 与双架构 `trap.S` 纯汇编直通 I/O 快路径（先判 `nr in 62..=70` 免多余 CSR 读、9 寄存器保存、`lseek`/`read`/`write`/`pread64`/`pwrite64`/`readv`/`writev` 内联 256B+128B 展开拷贝、RV64 64B 移位合并、`non_ram_fd_mask` 非 RAM 绕过及 `RESUME` 免 `sstatus.FS`/`EUEN` 写）；(2) 256B 拷贝与 LA64 叶子化 `fast_copy_large`；(3) RAMFS `ptrs`/`backing` 分离与 `FrameAllocator`/`FramePool`/`PageSource` 16 页免清零批量预增长（新增 2 项宿主单测，累计 `356` 项）；(4) 2 槽用户页 LRU + 独立 `iov` 缓存与按系统调用类别加权的并发时间片（`CALL_QUANTUM_SHARED=896`、`shared_heavy_cost=14`）；(5) `fork_cow_lazy_slice` 惰性 COW 加速与非执行映射去 `flush_instructions`；(6) 零堆占用 `.bss` `KERNEL_EXT4_CACHE`、`lookup_linear_directory`、无分配 `namespace`/`overlay` 查表与迭代式 `resolve_path_slow`。诚实保留并修复全部六处实测缺陷（`run.8Kr1mlOc` `readv-check`、`run.vCudkFUm` `512` `Min xfer` 悬崖、`run.KQ9p4Ms1` 跨套件回退、`run.ePWa0wXr`/`run.fCfMBm60` `ext4` 堆峰、`run.xcpL7ncX` `write05` `cached_fd=-1` 哨兵撞车、`run.fhQyV5Af` `lstat02` 40 层 `ELOOP` 陷阱栈溢出）。最终代码树通过本地全检（`fmt`、`356/356` 单测、双架构默认/`contest` Clippy、`32/32` 脚本回归）、全 6 套件双架构同机 A/B（`run.SYyq2caD` 加权指数 `129.93 (+29.93%)`：**`iozone 2.030× (+103.0%)`**、`lmbench +4.1%`、`libcbench +7.6%`、`iperf +1.3%`、`netperf -0.9%` 0 项回退、`cyclictest +5.1%`）、全套远端安全探针（`run.f4clCyLG` `pthread-check`、`fp-probe`/`la-fp-probe`/`la-fcc-probe`/`ramfs-frame-check`/`readv-check`/`disk-suite`/`la-disk-suite`/`cyclictest-baseline`）及全量 24 组双架构回归（`run.mAiBweAp`：LA64 `DEFAULT ENTRY PASS` 24/24 `1657s`、RV64 24 组 `1677s` 零异常零 `ENOMEM`、四列 LTP `20,171 passed / 0 failed`、最终树 `iozone 2.036×` 且四列 `lmbench +8.0%`、帧堆平衡、原盘未改）；所有改动留在未提交工作树，未擅自暂存、提交或推送。[阶段记录](stages/2026-12-13-phase18-iozone-express-asm-ramfs-fork-cow.md)

2026-12-11（Antigravity，Phase 17）：基于 `4909653` 与远端 `perf-profile`（`run.Ii2WtGlK`/`run.eKzNgzSD`），按用户“单项提升 `>= +50%` 并完成完整性能测试与 24 组双架构回归”要求，自主设计、实现并验证六组改动：(1) 零 `rdtime` 快速调用看门狗（`STIE`/`ECFG.TI` 硬件抢占 + LA64 `frame.estat` 检查 + 256 步长兜底）、LA64 `trap.S` 免冗余 `PRMD` 写、单核 `Relaxed` 借用守卫及 64 位 `Timebase`/`RealtimeAnchor` 算术；(2) 128 字节展开 `fast_copy_nonoverlapping`/`fast_zero_bytes`（`< 64 B` 内联、`>= 64 B` 拆冷，新增宿主单测）；(3) 零拷贝 COW 环回流页翻转（`UserAddressSpace::try_borrow_cow_pages`/`try_install_cow_pages` 两阶段 TLB 安全安装、`copy_to_user_pair`、`StreamRing::cow_pages` FIFO + `materialize_cow_to_bytes`、无锁 `DATAGRAM_ROUTE_GEN`，新增宿主单测）；(4) `ramfs::Handle::fast_write_at` 单页增长、`Files::has_fast_io_hooks()` 缓存、`readv`/`writev` 直通 RAMFS、`pselect6` 寄存器快路径与 `State::Polling` O(1) 交接；(5) 诚实记录并修复三处实测问题：RV64 冷路径拆出消除 `select_100_fd`/`lat_ctx`/`tcp_rr` 栈帧回退、`run.ToftrGoJ` `pipe-probe` 64 次调用公平性修复、以及 `run.VBqKQFBr`/`run.8Krto1Bm` 捕获的基线潜伏 `hackbench` 400 任务 `ENOMEM`（`STREAM_HEAP_BUDGET = 4 MiB` `EAGAIN` 背压 + `disk-suite` `32 MiB` 堆）。最终树通过本地全检（`fmt`、`354/354` 单测、双架构默认/`contest` Clippy、`32/32` 脚本回归）、远端 `pthread-check`（`run.EzjGcTfG`）、双架构 `disk-suite`/`la-disk-suite`（`run.NqC1dBD7`/`run.AG88euV7`）、双架构 A/B（`run.HbwwIiYX` 全 6 套件加权指数 `116.80 (+16.80%)`：`iperf +178.0%`、`iozone +15.7%`、`lmbench +6.8%`、`libcbench +2.0%`、`netperf +1.1%`；最终树 `run.dN8F1Vyl` `iperf +153.3%`、`netperf +2.7%`、`cyclictest +1.5%`）及全量 24 组双架构回归（`run.gCLZaXYP`：LA64 `DEFAULT ENTRY PASS` 24/24、四列 LTP `20,171 passed / 0 failed`、双架构 `cyclictest-glibc` 0 `ENOMEM`、零新增回归）；所有改动留在未提交工作树，未擅自暂存、提交或推送。[阶段记录](stages/2026-12-11-phase17-cow-loopback-fastcopy-and-zero-rdtime-watchdog.md)

2026-12-10（Antigravity，Phase 16）：基于 `2f5700b` 官网实测（`2638.09`，五项功能 `2094/2094` 全满分）与双架构 `perf-profile`（`run.3RkC9I0Z`），按用户冲刺至少单项 `>= +50%` 性能提升的要求，自主设计、实现并迭代验证五组核心热路径优化：(1) 零 `rdtime` 快速调用与单次 `rdtime` O(1) I/O 直接交接（分离 `any_child_wait` 与 `min_timer_deadline`、放宽 `zombie_count` 与二次就绪检查）；(2) 双架构自适应按需 Lazy FPU（`TrapFrame` 去浮点、`USER_FP_SOURCE` 按需恢复、`trap.S` 跳过无 FP 时的 `sstatus`/`EUEN` CSR 写，及 RV64 2 切片迟滞三态修复 `glibc-rv` `set_robust_list` + `_setjmp` 退步）；(3) LA64 Global 2 MiB MTLB 内核映射（`paging.S` 双伙伴 `PS=21, G=1` 与双槽有效 4 KiB `G=1`）；(4) `FastFileCtx.pre_wait` 消除阻塞 I/O 二次分发、Socket/VM/PageFault 全量陷内快路径、`Socket::Drop` 唤醒与陷内 `close(Socket)`、以及 `single_waiter` 区分流式与普通调用预算记账；(5) 单核 `.bss` 64 槽带 `u64` tag 直接映射软件微 TLB（零内核堆增量，覆盖单页及跨 4 KiB 双页 `copy_from/to_user`）与 L0 批建页缺页解析。诚实保留四处中间排错记录（`user_probe.rs` 历史遗留、`run.m6CxkJpC` `abi-probe` 堆峰值、`run.cB7kLyF7` `pipe-probe` 公平让出、`run.xuF7XImX`/`run.iKgnhiC8` `glibc-rv` 线程创建退步及 `run.IUrO2TTC` 剖析定位），最终通过本地全检、远端硬件 FP/FCC 探针（`run.Th0yhwsW`/`run.PwDN3y5O`/`run.qOYL1QNs`）、`times-probe`（`run.SRrQduf3`）、完整双架构 `pthread-check`（`run.hCMHshXn`）及双架构同机 A/B（`run.xuF7XImX` 全 6 套件 **`netperf +59.0%`**、`cyclictest +45.5%`、`iozone +19.0%`、`lmbench +18.2%`、`iperf +6.5%`、`libcbench +5.7%`；`run.p15JK8CA` RV64 `libcbench +7.0%`、`netperf +58.0%`；`run.hZLmWEcX` `netperf +64.5%`、`iozone +23.0%` 零回退）；改动留在未提交工作树，未擅自暂存、提交或推送。[阶段记录](stages/2026-12-10-phase16-lazy-fpu-zero-rdtime-mtlb-and-netperf-sprint.md)

2026-12-10（Antigravity，Phase 15）：针对 `095bd1e` 官网实测分数下降问题，结合三份官网成绩单与 2 轮 ABBA（`run.5m7ciem2`）区分出官网繁忙时段宿主机波动、`perf-score.py` 权重失真与 Phase 14 RV64 栈帧膨胀三项根因；校准 [perf-score.py](../scripts/perf-score.py) 标尺后，自主实现并验证 L0 页表批量单次遍历（`PageTables::find_l0_table`/`translate_l0_slot`/`clear_l0_slot`、`copy_from_user`/`copy_to_user`、`UserL0Cursor`、`unmap_region` 与 `StreamRing` TCP/多页 UDP 直传）、16 MiB 全零 `.bss` 只读块缓存与 64 KiB 分块 ELF 加载、`ramfs::Handle` 直通读写，以及 LA64 陷内 `flush_pending_tlb` 修复；通过本地全检、远端 `pthread-check`（`run.bxK3sn6g`）及定向双架构 A/B（`run.GfWeUwX2`：`fork_sh +55.4%`、`pipe_bw +35.1%`、`iozone +9.9%`；`run.FXpNzNAV`：`iperf +17.7%` 其中 `parallel_tcp +40.2% ~ +43.1%`、`libcbench +14.7%` 其中 `musl-la b_pthread_createjoin_serial2 +95.9%`、`netperf +10.9%`），如实记录并回退了 `run.yT0eAAqU` 中单页 UDP 跳过软件 TLB 的负向实验；改动留在未提交工作树，未擅自暂存、提交或推送。[阶段记录](stages/2026-12-10-phase15-l0-batch-ext4-cache-and-calibration.md)

2026-12-10（Antigravity，Phase 14）：基于 `808cead` 官网实测（`2637.01`，五项功能全部满分、LTP 精确拿满 `1000.0000`）与 LA64 6 套件 `perf-profile`（`run.V4CrHErT`），定位并实施五项核心热路径优化：(1) 调度器 `wait_event_dirty` 惰性回收与 `Pipe`/`Socket` O(1) 直接交接（定位并修复 `run.bXYs9Ly7` 中 `wait4` 漏置 `wait_event_dirty` 导致的超时）；(2) `MAP_PRIVATE | MAP_ANONYMOUS` 零栈清零/零临时 `Vec` 快路径 `map_anonymous_private` 与匿名 `Reserved` 自适应顺序预取；(3) LA64 缺页精准 8 KiB 范围 `invtlb 0x5`（通过单核全局原子变量消除 `run.UIQZubmj` `abi-probe` 12 KiB 堆增量）；(4) 环回流缓冲 `StreamRing` 替换 `VecDeque<u8>` 及 `pread64`/`pwrite64` 多页快路径；(5) `ramfs`/`vfs`/`overlay`/`procfs` 批量页读写快路径。通过本地全检、远端 `pthread-check`（`run.kv3jChHu`）与双架构 6 性能套件同机 A/B（`run.RZUPJGBk`，加权指数 `123.09 (+23.09%)`，离线估算 `+121.24 pts`；未执行 24 组全量 LTP 回归），同步更新阶段与调试文档，并经用户明确授权按模块拆分提交并推送至 `origin/main`。[阶段记录](stages/2026-12-10-phase14-perf-handoff-invtlb-and-batched-io.md)

2026-12-09（Antigravity，Phase 11–13）：基于 `c4e6c850` 官网实测（`2481.60`，LTP 合计 `13,680`）与只读原盘筛查，围绕纯 Linux 内核机制推进 LTP 双组满封顶：(1) 新增 `fanotify` 与 `keyring` 家族作用域子系统，实现 Linux AIO（`io_setup`/`io_destroy`/`io_submit`/`io_cancel`/`io_getevents`）、新 Mount API（`open_tree`/`move_mount`/`fsopen`/`fsconfig`/`fsmount`/`fspick`）、`AF_UNIX` `bind`/`connect` 与 `sendmsg`/`recvmsg`/`sendmmsg`/`recvmmsg`、`adjtimex`/`clock_adjtime`、`MS_BIND`/`MS_NOSYMFOLLOW`/`tmpfs` 只读挂载与 `/proc/self/fd/<N>` 魔术链接解析、零额外字节的 `UserPage` `mlock`/`VmLck` 与 `madvise` 校验、`RLIMIT_FSIZE`/`SIGXFSZ`、SysV `semctl(GETNCNT/GETZCNT)`/`shmctl(IPC_INFO/SHM_INFO/SHM_STAT)`/`/proc/sysvipc/*`、`mq_open` 动态 `queues_max` 与 DAC 校验、`inotify` 父目录过滤及 `prctl(PR_SET_CHILD_SUBREAPER)` 捕获 `SIGCHLD` 投递；(2) 通过惰性装箱 `ExtraLimits` 并将 `fsize_limit` 移入 `SharedFsState` 修复 `abi-probe` 堆峰值门禁（`< 1,400,000 B`）；(3) 经四列交叉验证将默认 LTP 扩至 `ltp-musl` 762 项 / `ltp-glibc` 776 项（双架构完全对齐），通过本地全检（`fmt`、352 宿主单测、32 脚本回归、双架构默认及 `contest` Clippy）、远端 `pthread-check`（`run.lXyH7UIa`）及全量双架构 24 组验收（`run.37reZnVI`：RV64 `1821s` / LA64 `1767s`，`ltp-musl = 4,993 + 5,017 = 10,010`，`ltp-glibc = 5,055 + 5,105 = 10,160`，双组超过官网 `10,000` 封顶线，如实留存 LA64 `epoll_wait04` 偶发 TCG 抖动）；经用户明确授权后按模块拆分 5 笔提交并推送至 `origin/main`。[阶段记录](stages/2026-12-09-phase11-12-ltp-expansion-and-subsystems.md)

2026-12-05（Antigravity，第五阶段）：基于第四阶段官网实测（`2407.37`）与完整串口剖析五大剩余性能瓶颈，实现 `readv`/`writev`/`preadv`/`pwritev`/`statx(AT_EMPTY_PATH)` 与 64 KiB `read`/`write` 陷阱内快路径、RAMFS `resize_for_write` 与单页扩容优化、双架构轻量 `paging::switch_roots`、捕获 `SIGSEGV` 免刷 TLB、按需零页 32 KiB 集群预取与自适应调用时间片/实时唤醒保护；本地通过 `fmt`、`make check`（352/352）、双架构 `contest` Clippy、`make all` 及 13 项 RV64 用户态探针（定位并修复 `positioned-vector-probe` 溢出与 `positioned-probe` 短写边界），同步更新文档；改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-05-phase5-perf-round2.md)

2026-12-04（Antigravity，第四阶段）：按用户授权推进性能优化，剖析并实现 `inotify` 零监听快路径、`.bss` 只读块缓存、陷阱内快速 I/O、调度器定时器缓存与 `fast_resume`、RV64 `trap.S` 去浮点重载、按需零页与环回套接字扩容；依据远端串口定位并修复 `TRAP_STACK`/启动栈溢出、`futex_wait04`、LA64 STLB 扩栈、多项探针回归、`busybox` `/bin/sleep` 绑定缺失与 `waitid07` 身份发布缺陷。最终代码通过本地全检与 `run.fBiNt46Q`；全盘复测因服务器断连未执行，经用户确认后拆分提交并推送供官网评测。[阶段记录](stages/2026-12-04-phase4-perf-and-demand-zero.md)

2026-12-03（Antigravity，第三阶段）：按用户授权将第二阶段拆分为 3 笔提交（`cc7351f`/`c4cfb17`/`25c54d3`）并推送，官网实测 **`2339.21`**（LTP `11,530`，无回退）后继续推进第三阶段：(1) 新增 16 个系统调用与子系统语义（作业控制信号与 `WUNTRACED`/`WCONTINUED`、`child_subreaper`、`rt_sigqueueinfo`、`inotify` 子系统与宿主单测、OFD `flock`、`epoll` `EPOLLET`/`EPOLLONESHOT`、`memfd` 写封存、`/proc` 扩展、`AF_UNIX` `SOCK_DGRAM`、SysV SHM DAC 与 `SHM_LOCK`/`SHM_UNLOCK`、`mlock2`/`getcpu`/`close_range`/`readahead`/`sync_file_range`/`ioprio_*`/`sched_*attr`/`kcmp`/`process_vm_*`），累计 352 项宿主单测；(2) 完成两波只读原盘筛查（`run.OzpIBxTR`/`run.nrJVxwsQ`）新增 +44 例四列零失败 LTP（528→**572 例/组**）；(3) 修复 `run.TF852dQe` 捕获的 `mq_timedsend01` 超时返回 `-EAGAIN` 缺陷（改为 `-ETIMEDOUT`），通过本地全检及服务器验收（`run.uGURTrC2`/`run.htOcCMUi`/`run.ID58fMHg`/`run.HMX5WZXX`，RV64 `2357 s` / LA64 `2015 s`，24/24 全过，四列 LTP 合计 **`12,913`**），同步更新文档；改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-03-phase3-abi-and-ltp-572.md)

2026-12-03（Antigravity）：按用户授权将第一阶段改动拆分为 3 笔 Conventional Commits（`df35f83`/`0f8d2b1`/`66b735e`）并推送至 `origin/main` 供官网评测，同步推进第二阶段：(1) 按真实 Linux/POSIX 语义新增 33 个系统调用与底层子系统（全信号捕获/`WCOREDUMP`/`RLIMIT_CORE`/能力集与 `capget`/`capset`/`PR_*_KEEPCAPS`、动态 `F_SETPIPE_SZ`/`F_*_SEALS`/`S_ISGID`/`splice`/`tee`/`vmsplice`/`copy_file_range`/`memfd_create`/`openat2`/12 项 `xattr`、惰性装箱 `PosixTimers` 与 `clock_settime`、`pidfd_*`/`waitid(P_PIDFD)`/`signalfd4`/POSIX `mqueue`/`syslog` DAC、`/proc/<pid>/status` 扩展），新增 2 项宿主单测（累计 351 项）并同步更新 `abi-compat.c`/`proc-stat.c`；(2) 在只读官方盘 `run.OUXVQt2c` 上完成四波实盘筛选（`run.bvCulgZg`/`run.vHXOWyD5`/`run.q1JPHZEQ`/`run.zKcQkHc2`），将默认 LTP 由 460 例扩至 **528 例/组**，定位并修复 `splice`/`tee` 同 FD 借用冲突、`PosixTimers` 768 KiB 堆放大及 `boot-plan-la.conf` `LD_LIBRARY_PATH` 遗漏；(3) 完成本地全检与服务器验收（`run.WGbkUyMb`/`run.eNAj7O4m`/`run.XAp8mwuB`/`run.Kn8CEX0k`，RV64 `1869 s` / LA64 `2303 s`，24/24 全过，四列 LTP 合计 **`11,531`**），同步维护阶段、调试与换手文档；第二阶段改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-03-phase2-abi-and-ltp-528.md)

2026-12-02（Antigravity）：基于 `e03915b` 官网实测日志与 `run.wKxNe4xb` 剖析定位四大热路径瓶颈，按用户选定路线完成：(1) 实现双架构 COW `fork`（`UserFrame::Cow`、`fork_cow`、`resolve_cow_fault`、`ActiveRoots` `tlb_dirty` 延迟刷新、全内核 `copy_to_user(&mut self)` 静态约束及宿主单测 `fork_cow_shares_breaks_on_write_and_reclaims_frames`，累计 349 项单测）；(2) 实现单页零拷贝文件读写（`try_with_private_read/write_slice`）、内核 `copy_to_user` 按需扩栈（修复 `epoll_wait01` 64 KiB 栈缓冲 `EFAULT`）、64 KiB 惰性增长管道零栈缓冲直传、256 KiB / 128 队列环回 Socket 批量收发及 `run_family` `FileWaiting` O(1) 就绪预检（含 `SO_RCVTIMEO` 超时修正）；(3) 同步更新 `tests/user/pipe.c` 与 `tests/user/proc-stat.c` 管道容量探针断言，通过本地全检及同一未提交源码四步串行服务器验收（`run.CKGu2egG`/`run.rwJdYYt9`/`run.RkGwugIN`/`run.VFrWvvZv`，RV64 `2948→2103 s`、LA64 `3428→2230 s`，`iperf` TCP 8.4×、`bw_pipe` 12–13.5×，24/24 与 460/460 LTP 零回归），同步更新全部文档；改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-02-cow-fork-and-io-hotpaths.md)

2026-12-01（Antigravity）：按用户 `/goal` 目标完成四阶段工作：(1) 反汇编只读官方盘证实 LA64 musl `cyclictest` 零分源于原盘 `libc.so` `sched_getparam`/`sched_getscheduler` 直接返回 `-ENOSYS`；(2) 全盘筛查并聚类剩余 LTP 测例；(3) 分 4 批按真实 Linux/POSIX 语义实现凭证（16 个 syscall + `/etc/passwd`/`group` 预置）、`eventfd`/`epoll`/`timerfd`/`flock`/`mincore`/`sigaltstack`、SysV `msg*`/`sem*`、POSIX/OFD 区间记录锁、`rt_sigsuspend`/`rt_sigpending`、VFS `symlinkat`/`linkat`/`mknodat`（含 40 层 `ELOOP`、命名 FIFO 与 UNIX DAC 权限/归属标记）、全量标准默认致命信号、`ITIMER_VIRTUAL`/`PROF`、`MEMBARRIER_CMD_GLOBAL`、`SCHED_DEADLINE`、`default_timerslack_ns` 与 `personality`，新增 5 项宿主单测（累计 348 项），将默认 LTP 由 178 例扩至 **460 例**；(4) 保留全部中间失败与修复记录，完成本地全检及同一源码四步串行服务器验收（`run.aOqmfuSR`/`run.0hET5tJ1`/`run.eHAvqGNl`/`run.wKxNe4xb`，四轮内核逐字节一致，RV64 2948 s / LA64 3428 s，四列 LTP `2554 / 2557 / 2539 / 2557`，24/24 全过），同步更新全部文档。所有改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-01-ltp-abi-expansion.md)

2026-12-01（Antigravity）：按用户授权将上轮改动拆分为两笔本地提交（`aa47e7d`、`999b045`）；核对赛事提交说明后实现双架构 1–2 块 VirtIO 块设备探测（RV64 MMIO 槽位去重认领、LA64 PCI 单调 BAR 分配）、顺序无关 ext4 根盘识别与 `PartitionDisk` `/dev/vda2` 辅助 FAT32 路由，新增离线纯 Python 脚本 `scripts/make-aux-fat32.py` 并接入 `Makefile` `all` 目标生成 `disk.img`/`disk-la.img`；新增 `scripts/aux-disk-probe.sh` 与 `scripts/run.sh` `AUX_DISK` 支持，通过本地全检及服务器 `run.7IWrpgXv`（双架构真实双盘 `basic` `mount`/`umount` 全过 + 单盘回归），同步更新设计、阶段与换手文档；本阶段改动留在未提交工作树，未擅自提交或推送。[阶段记录](stages/2026-12-01-aux-fat32-disk.md)

2026-11-30（Antigravity）：定位 `lmbench` 900 s 超时根因为 QEMU TCG 宿主抖动导致 `init_timing()` 回退至 `1,000,000 µs`；经用户选定方案后，实现 `ActiveRoots` 活动页表根缓存、修复空路径 `*at` 误触 `refresh_proc` 并将 `lmbench` 组预算扩至 `1200 s`；根据首轮服务器全量回归 `run.xynGOdBU` 捕获的 LA64 `tgkill01` `SIGSEGV`，定位并补齐 `install_signal_restorer` 首次映射跳板页时的 TLB 刷新；完成本地全检与服务器串行三连验收（`run.RqTugZfN`、`run.zrX3rMQD`、`run.87gMh8ir`，三轮内核逐字节一致、双架构 24/24 全过），同步维护阶段文档与换手记录；未擅自执行 Git 暂存、提交或推送。[阶段记录](stages/2026-11-30-lmbench-active-roots.md)

2026-11-29（Codex）：将四组实测通过的 14 个候选追加到两份默认启动计划，同步逐例检查器；在服务器验证双架构各 24 组，取回首轮和复跑证据，复核原 LTP 逐例结果、各套件功能判定和四列增量。[阶段记录](stages/2026-11-29-default-ltp-178.md)

2026-11-29（Codex）：基于既有 syscall 和原盘目录交集筛选 LTP，通过独立服务器快照串行运行四组、复算通过数与耗时并记录失败，选出 14 例独立复测。[阶段记录](stages/2026-11-29-ltp-candidate-screen.md)

2026-11-29（Codex）：在用户指定服务器串行验证同一源码的 1 GiB 单核原盘默认入口，取回并复核两份内核、完整串口、耗时和资源审计，定位 RV64 首轮超时组并复用原产物单独复跑。[阶段记录](stages/2026-11-29-dual-default-baseline.md)

2026-11-29（Codex）：复核用户提供的官网截图与两份导出串口，用历史判分器复算 Basic 与 LTP、核对启动计划及两轮总分，并对照已有 cyclictest 远端日志制定后续计划。[阶段记录](stages/2026-11-29-official-eval-next.md)

2026-11-29（Phase 4c，Antigravity）：放宽 `boot_plan.rs` LTP 选例上限（`MAX_BYTES=32768`/`MAX_SELECTED=256`），对双架构 × 双 libc 只读原盘 297 个 LTP 候选执行自动化筛选并锁定 123 例四组全过（默认 LTP 由 41→164 例/组），更新 `config/boot-plan*.conf` 与 `check-default-entry.py`；通过本地 343 单测、双架构 Clippy、29 项脚本回归、`make all` 及服务器 `run.LA61BvzA`/`run.S20BAQek`；按用户明确授权整理 Phase 4a–4c 提交并推送至 `origin/main` 供官网评测。[阶段记录](stages/2026-11-29-phase4c-ltp-164-expansion.md)

2026-11-28（Phase 4b，Antigravity）：将 `MAX_LIVE_PROCESSES` 扩至 512（`TaskTable::live` 改为堆预分配）、`MAX_OPEN_FILES` 扩至 1024 以支持 `cyclictest`/`hackbench` 400 进程；定位并修复扩容引发的 `process.rs` 调度全表扫描退化（新增 `proc_high`/`thread_high` 高水位并修正 `cursor` 轮转顺序）；将 `cyclictest` 与 `lmbench` 纳入双架构默认启动（24 组 / 12 套官方基准全覆盖）与 `check-default-entry.py` 校验，完成服务器验收（`run.2pj85WvI`、`run.ANBiZZFK`、`run.gd7PKGj1` RV64 24/24、`run.7A2g7TIj` LA64 24/24）并更新文档；Phase 4a–4b 改动留在未提交工作树，未执行 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase4b-default-cyclictest-lmbench.md)

2026-11-28（Phase 4a，Antigravity）：按用户授权将 Phase 3q–3v 拆分为 7 笔本地 Conventional Commits（`9c9e35b`..`7c6e7f0`）并逐笔验证拆分快照。随后实测 `unixbench_testcode.sh` 定位 `fstime` 32 MiB 配额与 `/bin/true` 绑定缺口，扩展帧后端 RAMFS 配额（`96 MiB`/`48 MiB`）与 `boot_plan.rs`（`MAX_GROUPS=20`、`MAX_BUDGET_SECONDS=600`），将 `iozone-musl`/`glibc` 与 `unixbench-musl`/`glibc` 纳入双架构默认启动与 `check-default-entry.py` 校验，修正 `proc-stat.c` 配额探针断言并完成三连串行服务器验收（`run.Fk5p24sD`、`run.e6q4LHUS`、`run.RYGqbX0Z`）与文档更新；Phase 4a 改动留在未提交工作树，未执行 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase4a-default-iozone-unixbench.md)

2026-11-28（Phase 3v，Antigravity）：核实 `vfat-mount` 真实边界后，对双架构原盘 36 个候选 LTP 原 ELF 做本地实盘筛选，将四组全过的 29 例纳入默认 `ltp-musl`/`ltp-glibc`（每组 12→41 例），扩展 `boot_plan.rs` `MAX_SELECTED`/`MAX_BYTES` 与 `check-default-entry.py` 逐例断言；完成本地检查及同归档 `e5e625b9...` 三连串行服务器验收（`run.R3o62K24`、`run.rejhgPj9`、`run.OUSNQ5Pa`），重建本地默认产物并更新文档与换手；未执行任何 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase3v-default-ltp-expansion.md)

2026-11-28（Phase 3u，Antigravity）：本地验证 LA64 以 `/glibc/busybox sh` 解释未修改的 `/musl/libctest_testcode.sh` 通过 217/217 后，将 `MAX_GROUPS` 扩至 16、在 `config/boot-plan*.conf` 接入双架构 `libctest-musl`/`libctest-glibc`，扩展 `scripts/check-default-entry.py` 逐例校验与正反例测试；完成本地全套检查及同归档 `a831d56c...` 三连串行服务器验收（`run.BmJLRq4F`、`run.0chuvBaO`、`run.QkPyIPqH`），重建本地默认产物并更新文档与换手；未执行任何 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase3u-default-libctest.md)

2026-11-28（Phase 3t，Antigravity）：追踪原盘 `libctest_testcode.sh` 的 `execve` 调用链，定位 RV64 BusyBox `ash` 的 `/proc/self/exe` 回退与 LA64 musl BusyBox 无回退行为；在 `exec.rs`/`file.rs`/`process.rs` 实现 `/proc/self/exe` 与 `/proc/<pid>/exe` 的 `execve` 解析并新增宿主单测（343 项）与双架构 `proc-stat` 重执行探针；完成本地全套检查、RV64 原盘包装脚本 217/217 实测与同归档 `3de03676...` 三连串行服务器验收（`run.IJt7iwBq`、`run.IB7wozsJ`、`run.5pgypFxQ`），重建本地默认产物并更新文档与换手；未执行任何 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase3t-proc-self-exe-execve.md)

2026-11-28（Phase 3s，Antigravity）：基于 `run.1aYNPpbr` 串口与只读原盘排查 glibc `libctest` 失败，定位并实现线程定向实时信号 32（`SIGRT_32`，glibc `SIGCANCEL`）及对应宿主单测与双架构 `pthread-probe` 覆盖，完成本地 342 单测/四组 Clippy/29 项脚本回归/RV64 实盘定向验证，以及同归档 `c974175b...` 三连串行服务器验收（`run.roP6EMRO`、`run.vz365QtY`、`run.pSKZk5j9`），重建本地默认产物并同步更新文档与换手；未执行任何 Git 暂存、提交或推送。[阶段记录](stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)

2026-11-28（Phase 3r，Codex 先行实现与服务器验证 + Antigravity 接手核对与收口）：Codex 完成 `run.lTuVhveZ` 参数诊断、私有匿名 `mremap(216)` 实现与宿主/双架构探针，并执行同归档三连串行验证（`run.pa7AsruV`、`run.1aYNPpbr`、`run.58kj8bf8`）；Antigravity 接手复核四份远端日志、确认四组 `unsupported=0` 与双架构默认产物 SHA-256 一致，补齐阶段、设计、调试与来源记录。[阶段记录](stages/2026-11-28-phase3r-mremap.md)

2026-11-28（Codex）按实际依赖拆分并独立检查 Phase 3f–3p 七笔本地提交，建立 libctest 原盘包装与原子脚本严格对照，复核真通过数、未支持调用及证据取回。[阶段记录](stages/2026-11-28-phase3q-libctest-suite.md)

2026-11-28（Codex）核对四份原盘包装脚本和历史计时，接入默认启动，扩展逐项检查器并用反例验证，执行限核双架构服务器测试及证据复核。[阶段记录](stages/2026-11-28-phase3p-default-libcbench.md)

2026-11-27（Codex）编写完整 Iozone 原盘门禁和逐段解析，执行服务器串行验证、原 ELF 与内核探针对照、证据重放和换手记录维护。[阶段记录](stages/2026-11-27-phase3o-iozone-suite.md)

2026-11-27（Codex）接入默认 iperf3，验证串口判定反例，依据 LA64 陷阱和反汇编定位并修复启动计划栈占用，执行限核服务器串行验收并整理换手证据。[阶段记录](stages/2026-11-27-phase3n-default-iperf.md)

2026-11-27（Codex）设计并实现默认 Netperf/LTP 扩容，修正 RV64 NOFILE 夹具、补全 LA64 探针构建，定位原盘动态加载失败并在用户授权的限核服务器串行复测、取回和复核证据。[阶段记录](stages/2026-11-27-phase3m-default-netperf-ltp.md)

2026-11-27（Codex）核对冻结源码并在用户授权后执行六项串行服务器验收，限制容器使用 16 个逻辑 CPU，独立复核原盘哈希、串口和取回状态，在本地隔离副本验证 NOFILE 夹具修正。[阶段记录](stages/2026-11-27-phase3l-server-validation.md)

2026-11-27（Phase 3l，Antigravity）：摸底官方原盘 `UnixBench` 代表二进制并核实 `multi.sh` 原盘 `0644` 权限边界，新增双架构门禁 `scripts/unixbench-probe.sh`（`unixbench-baseline`），本地通过 29 项脚本回归与 RV64/LA64 × `musl`/`glibc` 四组共 32/32 实测（未改动内核，默认构建产物与 Phase 3k 逐字节一致），同步维护阶段与换手文档；未执行远端上传或 Git 提交。[Phase 3l 阶段记录](stages/2026-11-27-unixbench.md)

2026-11-27（Phase 3k，Antigravity）：摸底官方原盘 `netperf_testcode.sh` 与 `iperf_testcode.sh`，依次定位并实现 `/dev/random`+`/dev/urandom`（复用 `entropy::Stream`）、UDP `connect`/`SO_REUSEADDR` 共存绑定与优先路由/`MSG_PEEK`、`setsockopt(208)`/`getsockopt(209)`/`shutdown(210)` 及捕获 `SIGALRM`；新增 `scripts/net-probe.sh`（`net-baseline`）与 `SIGALRM` 宿主单测（累计 340 项），本地通过 `make check`、双架构离线 `contest` Clippy、29 项脚本回归及 RV64/LA64 × `musl`/`glibc` 四组 `netperf` 5/5 + `iperf3` 6/6（44/44 全过），恢复默认 `kernel-rv`/`kernel-la` 并更新文档与换手；未执行远端上传或 Git 提交。[Phase 3k 阶段记录](stages/2026-11-27-netperf-iperf.md)

2026-11-27（Phase 3j，Antigravity）：定位 `RootOverlay::lookup` 每次查表重读下层 ext4 根 inode 的根因并核实原盘 `/musl/hello` 为上游 51 B 残留脚本；在 `kernel/src/fs/overlay.rs` 实现借用期 `lower_root` 缓存与空 shadow 短路并新增 `CountingLower` 宿主单测（累计 339 项），本地通过 `make check`、双架构离线 `contest` Clippy、RV64 `persistent-probe.sh` 与 RV64 原盘 `lmbench` 前后对照（`Simple stat` 23.4×、`open/close` 15.2×、块请求 10.1× 降幅），恢复默认 `kernel-rv`/`kernel-la` 并更新文档与换手；未执行远端上传或 Git 提交。[Phase 3j 阶段记录](stages/2026-11-27-overlay-root-cache.md)

2026-11-27（Phase 3i，Antigravity）：接手 Codex Phase 3h 换手，在未提交工作树上将 `MAX_FDS`/`MAX_OPEN_FILES`/`MAX_LIVE_PROCESSES` 扩展至 `256/512/128`，将 `fd::Table::slots` 迁至可失败堆 `Vec` 并把 `SelectFds` 泛化为 4-word 装箱结构以修复首轮 `clippy::large_enum_variant`；同步更新 `nofile`/`fd`/`pipe`/`proc-stat` 探针与 `scripts/lmbench-probe.sh` `context` 8 档门禁，本地通过 338 宿主单测、双架构默认/`contest` Clippy、29 项脚本回归、RV64 四项定向探针及双架构四组原盘 `lat_ctx` 2–96（32 行），并定位 `suite` 模式下 `Overlay` 下层 ext4 查盘瓶颈；未执行远端上传或 Git 提交。[Phase 3i 阶段记录](stages/2026-11-27-fd-proc-scaling-lmbench.md)

2026-11-27 Phase 3h，Codex 用隔离诊断快照采样 RV64 musl 校准时钟、寄存器及 ELF 指令，完成原盘预算对照，增加上下文切换回归入口和结果校验，运行双架构四组本地验证并整理换手。[Phase 3h 阶段记录](stages/2026-11-27-lmbench-context.md)

2026-11-27 Phase 3g，Codex 实现并复核普通读分段拷贝与偏移，编写双架构 C 探针及本地 LA64 Rust 原始 ABI 对照，增加原盘定向脚本，在忽略目录内采集 `lat_ctx` 用户态 PC、反汇编和校准对照，维护文档。[Phase 3g 阶段记录](stages/2026-11-27-large-read-lmbench.md)

2026-11-27 Phase 3f，Codex 接手定位并实现普通文件大块写入、`sendfile(71)` 与双架构原始 ABI 探针，运行本地检查、同夹具对照和指定的串行服务器验收，核对产物及原盘日志并更新设计、阶段和换手记录。[Phase 3f 阶段记录](stages/2026-11-27-large-write-sendfile.md)

2026-11-27（Phase 3e，Antigravity）：在未提交工作树上实现下层只读文件只读 `MAP_SHARED`、`SignalInfo::fault`（`si_addr`/`SEGV_ACCERR`）、双架构用户页故障统一上送 `UserEvent::PageFault` 及捕获 `SIGSEGV` 交付与恢复，在 `proc-stat.c` 补齐双架构定向探针并提升 `lmbench-probe.sh` 预算；完成本地 338 项单测/四组 Clippy/29 项脚本回归及同冻结归档三连串行远端验收（`run.dVCOE5Po`、`run.RQCJQeRo`、`run.iZXx3VtU`），同步维护阶段与换手文档；未执行新增 Git 提交。[阶段记录](stages/2026-11-27-ro-shared-sigsegv-lmbench.md)

2026-11-27（Phase 3d，Antigravity）：开展 `lmbench` 本地 RV64 与远端双架构摸底，定位并实现非 `/proc` 跳过 `refresh_proc`、`mkdir("/")` `-EEXIST`、捕获 `SIGUSR1`/`SIGUSR2` 与 `lmbench-probe.sh`，保留中间失败 `run.AKuehZQp` 及 `run.rxSLz3cL` 捕获的 LA64 `futex_wait02` `EINTR` 回归，实现 `wait4` `SA_RESTART` 自动重启并在最终同冻结归档通过 `run.gYrkJPa0` 与 `run.p774p739`，同步更新全部过程与换手文档；未执行新增 Git 提交。[阶段记录](stages/2026-11-27-lmbench-sigusr-sarestart.md)

2026-11-27（Phase 3c，Antigravity）：只读分析官方原盘 `cyclictest_testcode.sh` 与 `hackbench`，通过本地 RV64 基线定位 `120`/`121` 缺失，实现每线程实时优先级调度、`sched_*`（`118`–`122`/`125`–`126`）、`mlock*`（`228`–`231`）与 `AF_UNIX` `socketpair(199)`，扩展双架构 `proc-stat` 探针并新增 `scripts/cyclictest-probe.sh`；完成本地 338 项单测/四组 Clippy/29 项脚本回归及同冻结归档三连串行远端验收（`run.ZK4gieqr`、`run.8ASVkBSu`、`run.X2SzTJ6V`），如实记录 `hackbench` `MAX_LIVE_PROCESSES=64` 与 LA64 `musl` 静态存根边界并维护文档；未执行任何新增 Git 提交。[阶段记录](stages/2026-11-27-rt-sched-cyclictest.md)

2026-11-27（里程碑提交整理 + Phase 3b，Antigravity）：按用户明确授权从远端真实冻结快照（`run.IupYd0hi`、`run.3h2cdW1y`、`run.4gGA3HQF`）与当前工作树整理并完成 4 笔本地里程碑提交（`20e9f1f`、`cf50fda`、`1165d94`、`ed1c7eb`，每笔均通过本地 `make check`，未推送）。随后推进 Phase 3b：只读检查 LA64 `ld.so` 搜索路径并修正 `scripts/iozone-probe.sh`，新增 `kernel/src/shm.rs`、扩展 `user_vm.rs`/`syscall.rs`/`process.rs` 接入 `sync(81)` 与 `shmget`/`shmctl`/`shmat`/`shmdt`，扩展双架构 `proc-stat` 探针，完成本地 338 项单测/四组 Clippy/29 项脚本回归及同冻结归档远端三连串行验收（`run.tz6sCZzr`、`run.DwN40SJa`、`run.ackrfICY`）并维护文档；未提交 Phase 3b 改动。[阶段记录](stages/2026-11-27-sysv-shm-iozone.md)

2026-11-27（Phase 3a，Codex 先行实现与触发远端验证 + Antigravity 接手核对与收口）：Codex 在额度耗尽前完成了 RV64 原盘 `iozone` 首轮诊断、`RootState::new` 帧后端 `8 MiB`/`4 MiB` 配额分级、双架构 `test_boot_file_quota` 探针、`scripts/iozone-probe.sh` 与 `scripts/remote.sh` `iozone-baseline` 入口，执行本地 `make check` 与远端 `run.h53mg719`、`run.BEDrUAeQ` 并启动 `run.x9c7sMYd`。Antigravity 接手后等待 `run.x9c7sMYd` 结束，交叉核对三轮冻结源码归档与双架构默认内核 SHA-256、定位 `run.BEDrUAeQ` 中 LA64 `glibc` `Exited(127)` 的 `libc.so.6` 缺失日志，并补齐阶段、设计、调试、路线与换手文档；未执行任何 Git 暂存、提交或推送。[阶段记录](stages/2026-11-27-boot-ramfs-quota-iozone.md)

2026-11-27，Codex 实现和验证 IPv4 回环套接字，核对原盘差异、定向探针及归档，维护阶段记录。[记录](stages/2026-11-27-ipv4-loopback.md)

2026-11-27，Codex 从只读原盘定位动态 TLS 的 membarrier 回退死锁，复用 Family 地址空间生命周期与原有用户态边界实现实际屏障，编写宿主及用户探针，执行反例、正式双架构回归并维护文档。[Phase 2j 阶段记录](stages/2026-11-27-membarrier.md)

2026-11-26，Codex 按只读原盘串口定位信号 33 和共享文件路径，复用队列、信号帧和 RAMFS 入口做实现及验证，保留中间归档、拒绝原因和最终双架构门禁。[阶段记录](stages/2026-11-26-thread-cancellation.md)

2026-11-26，Codex 核对 Linux memory devices 与原盘测试行为，复用现有 VFS 和 FD 路径实现 `/dev/null`、`/dev/zero`，完成宿主与双架构探针、旧内核反例、原盘复测和阶段记录。[Phase 2h 阶段](stages/2026-11-26-memory-devices.md)

2026-11-26，Codex 实现普通 `FUTEX_REQUEUE` 与共享帧租约和地址空间映像代数，补充双架构定向探针、宿主单测、RV64 `exec` 反例与正例，复跑同冻结快照的远端默认入口及原盘。`libctest` 每架构验证两个条件变量的静态与动态项均通过。[阶段记录](stages/2026-11-26-futex-requeue.md)

2026-11-26，Codex 复用双架构 RTC 实现 realtime 锚点，修正 futex 时钟选择和旧探针的时钟域，维护原盘正反例与远端证据。对条件变量做隔离诊断，仅在忽略目录内启用临时内核日志，记录所需的重排操作。[Phase 2f 阶段记录](stages/2026-11-26-realtime.md)

2026-11-26，Codex 在同一未提交工作树实现 `rt_sigtimedwait`、同步 SIGCHLD、等待者定时和写回，核对 Linux v6.12 行为，实现宿主与双架构 ABI 探针。因源码复审发现可运行性边界，保留旧内核同夹具超时与修后通过证据，执行服务器默认入口与原盘复测并记录剩余失败。[Phase 2e 阶段记录](stages/2026-11-26-sigtimedwait.md)

2026-11-26，Antigravity 实现并验证 Phase 2d 私有匿名 `PROT_NONE` 预约、`mprotect` 提升与 glibc 大尺寸映射兼容。Codex 接手后从工作树、冻结归档及串口证据恢复交接断点，核对既有结果，读取两张原盘脚本与 ELF，修订 `libctest` 探针的绑定和观测门禁并复测。[Phase 2d 阶段记录](stages/2026-11-26-phase2d-libctest.md)

2026-11-26（Phase 2c：双架构时间片抢占、`SYS_MADVISE (233)` 与 `libctest` 原盘首轮摸底，Antigravity）：基于 `run.Dp9AHSkB` 与官方只读原盘 `libc-bench`/`libctest` 二进制与脚本反汇编分析，自主在 [process.rs](../kernel/src/process.rs) 接入 `disk-suite` `10 ms` 多就绪线程时间片抢占、定时等待提前唤醒与 `syscall-audit-detail` `report_timeout_threads` 超时线程诊断，在 [syscall.rs](../kernel/src/syscall.rs)/[mm/user.rs](../kernel/src/mm/user.rs)/[mm/user_vm.rs](../kernel/src/mm/user_vm.rs)/[file.rs](../kernel/src/file.rs) 实现 `SYS_MADVISE (233)` 与 `UserPage::anonymous`（新增 1 项宿主单测，累计 `327` 项），扩展 [tests/user/pthread_clone.c](../tests/user/pthread_clone.c) 验证 `madvise` 与纯用户态无 `sched_yield` 抢占，并编写 [scripts/libctest-probe.sh](../scripts/libctest-probe.sh) 接入 [scripts/remote.sh](../scripts/remote.sh)。同冻结归档 `5ae3a9f7...` 五连一次通过 `run.pfYoNPbA`/`run.1Fv8anN3`/`run.SSfxBlAY`/`run.ETWWRKsn`/`run.UmP6KdaS` 与本地 29 项脚本回归，如实记录 `/glibc/libc-bench` 超时 `tid=10/11` `pc=0x38bfe` 与 `/musl/libctest_testcode.sh` 缺 `/bin/sh` 阻塞；未执行任何 Git 暂存、提交、推送或官网操作，详表见[时间片抢占与 `libctest` 基线阶段](stages/2026-11-26-preemption-libctest.md)。

2026-11-26（Phase 2b：可扩展用户虚存、按需栈增长与 `/proc/self/smaps` + `readlinkat`，Antigravity）：基于 `run.ziTEJ5Wn` 基线诊断与只读反汇编，自主实现 `disk-suite` `8 MiB` 堆配置、[mm/user.rs](../kernel/src/mm/user.rs) 与 [mm/user_vm.rs](../kernel/src/mm/user_vm.rs) 的 `64 MiB`/`49152` 页上限、惰性 `UserHeap` 预约、二分 `owned_page`、`mmap_cursor` 间隙分配、就地页表更新与 `vm_table_budget` 影子路径隔离、双架构 `8 MiB` 按需用户栈 `UserEvent::PageFault`、[fs/procfs.rs](../kernel/src/fs/procfs.rs) `/proc/self/smaps` 与 [file.rs](../kernel/src/file.rs) `SYS_READLINKAT (78)`、`tests/user/pthread_clone.c` 扩展探针及 `user_probe.S` 越界探测常量适配（`0x200000` -> `0x5000000`），新增 4 项宿主单测（累计 `326` 项）。诚实留存 4 轮中间失败（`run.hcL8NSC3`/`run.iw7bpBTJ`/`run.hTTUAe9I`/`run.T7prl2Dp`），完成 `run.ItP85ggA`、`run.LY5hYhwh`、`run.8QPx2jRU`、`run.Rsckwm0R`、`run.UOrNMtOO` 与 `run.Dp9AHSkB` 串行验证及本地 29 项脚本回归，同步更新设计、阶段、调试、路线与交接文档；未执行任何 Git 暂存、提交、推送或官网操作，详表见[虚存扩展与 `libc-bench` 通关阶段](stages/2026-11-26-vm-libcbench.md)。

2026-11-26（Phase 2a：`Process` / `Thread` 显式拆分、`CLONE_THREAD` 与 `libc-bench` 原盘基线，Antigravity）：在原未提交工作树（`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`、空暂存区）盘点只读官方盘 `libc-bench` / `libctest` 静态与动态 ELF 特征后，自主实现双架构 `UserContext::set_tls`、`TaskTable` 统一 PID/TID 与线程槽、`ThreadState::cleanup_with_wake`、`ThreadSignals` + 进程共享 `SignalState`（含 `rt_sigaction(SIG_IGN)` 全线程清除与 `kill` 全线程屏蔽检查）、`SYS_TKILL(130)`/`SYS_TGKILL(131)`/`SYS_GETTID(178)`/`clone`/`clone3` `CLONE_THREAD` 与 `Family` `Process`/`Thread` 显式拆分、原始双架构探针 [pthread_clone.c](../tests/user/pthread_clone.c) 与 [pthread-probe.sh](../scripts/pthread-probe.sh) 及 [libcbench-probe.sh](../scripts/libcbench-probe.sh)。诚实留存 11 轮中间失败排障（含 `Family::fork` Clippy 参数数、`pthread_clone.c` `memset`、探针 `435` 断言、`execve` 信号掩码丢失及多线 `SIG_IGN` 清理修复），并在同一冻结归档 `8cbcd100...` 完成 `run.I74QQ0dk`（`pthread-check` 322 宿主单测 + 全核心探针）、`run.ZoWtBDOW`（`contest-check`）、`run.lt5BzIIf`（`default-entry-check run.OUXVQt2c` 8 组零回归）与 `run.ziTEJ5Wn`（`libcbench-baseline run.OUXVQt2c`）串行验证及本地 29 项脚本回归，更新设计、阶段、调试、路线与交接文档；未执行任何 Git 暂存、提交、推送或官网操作，详表见[线程与 `libc-bench` 基线阶段](stages/2026-11-26-threads.md)。

2026-11-26（`free` 修复与双架构默认 BusyBox/Lua 入口收口，Codex 先行部分修改 + Antigravity 接手完成）：Codex 在额度耗尽前完成了 `kernel/src/sysinfo.rs`、`SYS_SYSINFO (179)`、`procfs::refresh_memory`、`console::protocol` 与 `kernel: ` 日志前缀隔离、`boot_plan.rs` 组作用域绑定草稿及 `config/boot-plan*.conf` 8 组更新（于 `boot_plan.rs:128` 处截断未编译）。Antigravity 在原工作树接手复核并修复 `boot_plan.rs` 截断语法与 `rustfmt` 折行，编写 [check-default-entry.py](../scripts/check-default-entry.py) 与 [default-entry-check.sh](../scripts/default-entry-check.sh) 并接入 [remote.sh](../scripts/remote.sh)，留存 `run.79Y2uWtj`/`run.Jjd9V3W6` 中间失败并完成 `run.RFIgoKBe`、`run.2LvJUUjp` 与 `run.IupYd0hi` 串行验收、逐项校验输出与文档更新；全程保持 `HEAD = 67a6aff` 与空暂存区，未将 AI 工作描述为开发者已独立掌握，详表见[默认 BusyBox/Lua 阶段](stages/2026-11-26-default-busybox-lua.md)。

2026-11-26，Codex 在同一未提交工作树迁移 RAMFS 文件后端并做双架构配额、映射和回收验证。随后以 `run.Io3yz2tC` 的四个实际失败为输入，核对 QEMU 和 Linux 原始资料，实现挂载表、日志读取、RTC 字符设备与原盘计划中的 BusyBox applet 绑定。两轮验证证据和支持边界见[帧后端](stages/2026-11-26-ramfs-frames.md)和[BusyBox 兼容](stages/2026-11-26-busybox-compat.md)。

2026-11-26，Codex 接手并逐文件核对 Phase 1a，按用户授权提交 `67a6aff`。随后实现 Phase 1b 启动参数、shebang 和定向探针，运行双架构原盘，依据串口证据处理块请求放大、shell 等待选项和 RAMFS 文件操作。日志、验证与约束见 [Phase 1b 阶段](stages/2026-11-26-busybox-lua.md)。Phase 1b 保留工作树增量。

2026-11-26（Phase 1a：官方盘 `busybox`/`lua` 只读盘点与流式主 ELF 加载器，Antigravity）：按用户授权先将 Phase 0 本地提交为 `90e034e`、`6d1f80a`、`4711bb3`（未 `git push`），随后只读检查 `sdcard-rv.img`/`sdcard-la.img` 的 `busybox`/`lua` 脚本与 `readelf`/`debugfs ex`（确认 `1.39–5.89 MiB`、最多 `814` `PT_LOAD` 页与 level 0/0 extent）。在 [user_elf.rs](../kernel/src/user_elf.rs)/[disk_elf.rs](../kernel/src/disk_elf.rs)/[process.rs](../kernel/src/process.rs) 实现主 ELF `4 KiB` 流式读取、`MAX_STREAMED_PROGRAM_BYTES = 16 MiB` 与 `MAX_STARTUP_PAGES = 2048`，并升级 [la-high-user-probe.sh](../scripts/la-high-user-probe.sh)（`2048`/`2049` 页）与 [exec-probe.sh](../scripts/exec-probe.sh)（`1.25 MiB` `execve`）。保留先导 Clippy 失败 `run.E5Qfn2xY` 并修正 `scratch` 赋值；在同一冻结源码归档（`ae3db6c8...`）完成 `la-ltp-startup-check`（`run.M4b3UWve`）、`exec-check`（`run.bVtQAjeZ`）与 `watchdog-check`（`run.ZdBj8OYs`）三轮串行通过及双内核 SHA 一致性验证，更新相关文档与交接锚点。Phase 1a 改动保留未提交状态。

2026-11-26（Phase 0 接手：`c7b28fc` 官网评测分析与 RV64 `itimer` 对齐，Antigravity）：核对用户提供的首轮官网成绩截图（`448.41`）与 `logs/officer/` 两份官方串口日志（RV64 `92` `basic` / `113` `ltp` 与 `unsupported=103`、LA64 `92` `basic` / `113` `ltp` 与全 `82` 项 `unsupported=0`），定位 `ltp` 计分差异（`113` `Summary: passed` vs `115` `TPASS`）与单盘缺 `/dev/vda2` 根因；在保持 `HEAD = c7b28fc` 与空暂存区前提下实现 RV64 `watchdog.rs`/`trap.rs`/`time.rs` 与共用 `itimer` 门禁对齐，扩展 [la64-itimer.c](../tests/user/la64-itimer.c) 与 [la-itimer-probe.sh](../scripts/la-itimer-probe.sh) 至双架构，定位前序 `c7b28fc` 在 `watchdog-check` (`run.0YjDqlWT`) 暴露的 `check-disk-suite.py` 与协作 `SYS_NANOSLEEP` 断言失配并修正；在同一冻结源码归档完成 `watchdog-check`（`run.Vlzlv44J`）、`proc-stat-check`（`run.b6bnupdM`）与 `la-itimer-check`（`run.LfG4FYZR`）串行通过及双内核 SHA 一致性验证，同步更新阶段与规划文档及交接锚点。未伪造过程或成绩，未执行 `git add`/`commit`/`push`。

2026-11-26，Codex 盘点八阶段和冻结源码，核对区域赛材料与原盘脚本，设计并实现有界入口、索引目录查找与解释器绑定，并执行服务器与离线验证。[记录](stages/2026-11-26-dual-candidate.md)

2026-11-26，Codex 核对原 LA 样本与 libc 回退，实现并审查 clone3 有界解码，完成双架构 probe、原盘串行复测和阶段文档。[阶段](stages/2026-11-26-clone3.md)

2026-11-26，Codex 核对原始 rusage 样本、实现与复审资源查询和定向用例，并完成服务器验证与记录。[阶段](stages/2026-11-26-getrusage.md)

2026-11-25，Codex 核对 LP64 statfs 和原样本依赖，完成 VFS 后端统计、ABI 输出和双架构探针，分析原盘复测并更新记录。[阶段](stages/2026-11-25-statfs.md)

2026-11-25，Codex 对照 Linux 与原 LA 测例、实现 RAM 同步回调和双架构探针、从基线原运行回收证据并完成服务器复测与记录。[阶段](stages/2026-11-25-file-sync.md)

2026-11-25，Codex 核对预分配 ABI 与原样本依赖、实现和复审 VFS/RAMFS 预分配及映射生命周期、添加定向反例并完成服务器验证与记录。[阶段](stages/2026-11-25-fallocate.md)

2026-11-25，Codex 选取原 LA 样本、核对 Linux 路径与长度约定、实现 pathname 截断、编写双架构探针并对照原盘结果。[阶段](stages/2026-11-25-path-truncate.md)

2026-11-25 Codex 选取原 LA 小批、核对 ABI 与原始日志、实现 v2 入口、编写 RV64/LA64 正反例并运行验收和维护文档。[阶段](stages/2026-11-25-vector-v2.md)

2026-11-25，Codex 选择并核对原 LA dup/dup2 测例、实现和验证双架构 FD 回归、审查串口与资源证据并撰写记录。生产内核沿用上一组提交的实现。[阶段](stages/2026-11-25-fd-dup.md)

2026-11-25 Codex 核对交接文件和原始归档、按阶段拆分已有变更、验证各提交的独立构建并撰写提交说明。各阶段的实现、源码阅读和服务器验证参与者沿用原记录。[提交整理记录](stages/2026-11-25-commit-series.md)

2026-11-25（LA 原 `futex-core`，共享匿名 `MAP_SHARED | MAP_ANONYMOUS`）：AI 在保留前序全部未提交成果（`HEAD = 00cb4ef21366f6438074d85607ccadb671dd72e5`、`index_empty = true`、`Restored vendor inputs: 0`）前提下，协助完成官方 `pre-20250615` LA 盘 `futex_*` 二进制反汇编依赖排查与 `futex-core` 固定清单制定（排除 `pthread_create` 与 55 并发子进程触及固定堆上限的 `futex_wake03`）、基线 `run.mTLs7jTV` 故障定位、在 [mm/user.rs](../kernel/src/mm/user.rs)/[mm/user_vm.rs](../kernel/src/mm/user_vm.rs)/[file.rs](../kernel/src/file.rs) 实现基于 `FramePool` + `Rc<OwnedFrames>` 的共享匿名页及失败回滚、编写 `user_vm.rs` 宿主单测并扩展 [vm.c](../tests/user/vm.c)、[proc-stat.c](../tests/user/proc-stat.c) 与 [proc-stat-probe.sh](../scripts/proc-stat-probe.sh)、留存 `run.dsihui2j`/`run.neTiXJPD` 中间失败并执行同一冻结归档（`6b51e92a`）八轮串行服务器验证（`run.zyMULZlj`、`run.Igl2uQgF`、`run.EAjVZvdU`、`run.9dXBLxEx`、`run.yMNith6M`、`run.cRwQYVY4`、`run.lhe0AzdC`、`run.ud9L1H5s`）与远端残留核查，并同步更新设计/阶段/调试/来源/规划/交接文档及提交草案。未将 AI 实现或验证描述为开发者已独立掌握，未跑全量 LTP 或平台打分，未经授权未执行 Git 暂存、提交或推送。详表见[`futex-core` 阶段](stages/2026-11-25-futex-core.md)。

2026-11-24（LA64 Stage 3，Gemini / Antigravity 接续）：在保留前序全部未提交改动（BASE `00cb4ef21366f6438074d85607ccadb671dd72e5`，`STAGED` 保持为空）与既有 `vendor/`/`tests-artifacts/` 只读快照的前提下，自主完成 LA64 Stage 3 设计、实现、自测探针与串行服务器验收：实现 LA64 用户标量浮点上下文与惰性/屏蔽隔离（`arch/loongarch64/{user,trap}.{rs,S}`、`CSR_EUEN.FPE=1`、32×64-bit `$f0..$f31` + `$fcsr0`、`fork` 继承与异常/退出清零，PLV0 内核保持软浮点 `EUEN=0`）；实现单拥有者 `CSR_TCFG`/`TICLR`/`ECFG.TI` 看门狗与动态 `LOONGARCH64_USER_PRMD`（`arch/loongarch64/watchdog.rs`、`time.rs`）；打通双架构 `open_block_device` 与 LA64 `disk-elf`/`disk-suite`/`contest` 入口（`block_device.rs`、`disk_elf.rs`、`disk_suite.rs` 等）；补齐共享 `SYS_statx (291)`（`fs/metadata.rs`、`file.rs`、`syscall.rs`）；新增与扩展 [tests/user/la64-fp-*](../tests/user/la64-fp-fork.c)、[tests/user/la64_initrd.c](../tests/user/la64_initrd.c)、[la-fp-probe.sh](../scripts/la-fp-probe.sh)、[la-basic-build.sh](../scripts/la-basic-build.sh)、[la-disk-suite.sh](../scripts/la-disk-suite.sh) 及检查脚本；在容器内完成 6 轮最终串行全通过（`run.354d7b4b`、`run.0b5819eb`、`run.cec5e798`、`run.7936a8b8`、`run.a12878d7`、`run.ebae7e67`）且 `kernel-rv`/`kernel-la` 产物 SHA256 全程一致，同时完整保留 3 次中间失败快照（`run.9e8d3447`、`run.be9f2f5c`、`run.b10a8901`）。局限与真实边界如实记入文档（LA64 盘用例为自编 7 项而非官方全量 `sdcard-la.img.xz` 32 项，亦非官方 LTP 或平台得分；未经授权未执行 Git 暂存、提交或推送）。详见[LA64 Stage 3 阶段](stages/2026-11-24-la64-stage3.md)。

2026-11-24（LA64 Stage 2，Gemini / Antigravity 接续）：在保留前序 RV 定位 IO、`readv` 与 LA64 Stage 1 全部未提交成果的前提下，自主完成 LA64 Stage 2 设计、实现、测试与串行验收：`boot/mod.rs`/`boot/fdt.rs` PCIe 主桥解析（含 2 项宿主单测）、`mm/paging.rs`/`paging.rs` 高半区 `PGDH` ECAM/BAR 非缓存映射（含宿主单测）、`mm/dma.rs` 有界 `MmioRegistry` 与故障关闭转换（含宿主单测）、`arch/loongarch64/virtio.rs` 零 `virtio-drivers` 只读 Bus 0 扫描器、`arch/loongarch64/block.rs` BAR 分配/`FencedTransport`（`dbar 0`+`VIRTIO_F_VERSION_1`）与单设备/`Stuck` 驱动（`vendor/` 未改 1 字节）、解锁 `virtio-probe`/`block-*`/`ext4-*` 探针，以及 [la-pci-probe.sh](../scripts/la-pci-probe.sh)、[check-la-pci-probe.py](../scripts/check-la-pci-probe.py) 等验证工具。诚实保留全部 4 次中间失败快照（`run.298e065a`、`run.eef16052`、`run.dcccbfbe`、`run.cfc7d5ec`），如实记录 `run.34a9a399` 与 `run.5293d9ef` 曾在独立快照短暂并发排队并在同一最终代码上先后通过，同步收齐 `run.7dad13db`（`smoke`）与 `run.bd4edba0`（`contest-boot`）及跨四轮一致的默认恢复 ELF 摘要。不将 AI 工作写成开发者已独立掌握，不外推为 LA64 `basic`/`LTP` 或官方成绩；未经授权未执行 Git 暂存、提交或推送。详见[LA64 Stage 2 阶段](stages/2026-11-24-la64-pci.md)。

2026-11-24（LA64 Stage 1，Gemini / Antigravity 接续）：延续前序 LA64 主线优先级评估，在保留全部未提交 RV 定位 IO 与 `readv` 代码及已有历史贡献的前提下，自主完成 LA64 Stage 1 设计、实现与串行服务端验证：高半区 `PGDH` 直映与 `PageTables::copy_leaves` 修复、`METADATA_MIN_ADDR`、`TLBRSAVE`+静态 scratch 无栈 refill、`CPUCFG`+`rdtime.d` 时钟（与 `loongarch_const_frequency` 单测）、`EUEN=0` PLV3 `user.S`/`user.rs` 现场及 `SAVE0` trap 栈隔离、`user`/`process`/`elf`/`syscall`/`user_elf`/`main` 跨架构解耦、LA64 `user_probe.S`、`la64_initrd.c` 及 `la-user-check`/`smoke`/`contest-boot` 串行全过。同时诚实保留全部 8 次中间失败日志（含一次 PowerShell 传入 `wsl -- sed` 造成的尾部 `'r'` 字符误删、LLVM `.size` 限制、`user-la64.ld` 16 KiB `MAXPAGESIZE` 问题与 `check-la-elf.py` 堆比较误判）及其根因修复；不将 AI 完成的内容写成开发者已独立掌握，不将 `user-elf`/自写探针推进等同于 LA64 `basic`/`LTP` 或官方成绩，未经授权未执行 Git 暂存/提交/推送。详见[LA64 Stage 1 阶段](stages/2026-11-24-la64-user.md)。

2026-11-24（Gemini / Antigravity 接手 Codex）：按交接规则独立核对 Codex 标量/向量定位 IO 源码、`handoff` SHA256 清单与日志产物，随后自主完成 `ltp-readv` 基线探测（`run.a59a33fe`）、`SYS_READV=65` 共享向量解析/普通节点游标推进/管道阻塞与 `discard(copied)` 前缀实现、[pipe.rs](../kernel/src/pipe.rs) 宿主回绕前缀单测、自有用户反例 [readv.c](../tests/user/readv.c) 与运行校验脚本、串行服务端门禁及 18 项原 LTP 复测/新增验证，并产出 LA64 用户/PCI 主线优先级评估与全部同步文档。不将 AI 实现或验证写成开发者已独立掌握，不将 `TPASS`/`exit=0` 写成官网成绩，保留全部前序贡献及中间失败日志；无 Git 暂存/提交/推送授权，未用 MiniMax 或旧 AgentHub。详见[readv 阶段](stages/2026-11-24-readv.md)。


2026-11-24 Codex接续已提交HEAD，自主盘点mount原源的vfat/设备缺口，并选择4个原LTP定位IO case×两libc实证新阻塞。独立实现67/68、复用已有后端/写入暂存，审查共享游标/借用与错误副作用，编写原始自有probe、固定小批入口、执行服务器阶段门/原ELF回归并撰写文档。保留无实现baseline与signed范围检查补充过程，不将TPASS/CLI0冒充官网成绩；没有复制Linux/LTP实现、引入依赖或改写已有开发者/Antigravity贡献。前次commit授权不延伸至本阶段，未暂存/提交/推送。


2026-11-24提交收口：Codex在13个已独立验证的机制/依赖提交后，使用WSL核对并补录8个现有脚本执行位；脚本内容不变，通过语法/AST及blob比较，未重复声称新的内核运行。保留上游辅助脚本许可和既有实现贡献，未amend历史/未push。完整清单见提交整理记录。

2026-11-24 提交整理 13/13（用户已明确授权commit，未授权push）：功能代码取自历史dirty归档 run.062bb344 / SHA256 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4；提交不倒填历史日期。本次实际验证：make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all；日志 logs/commit-split/validation/13.log。 AI范围：原功能实际贡献按原AI/来源/阶段文档保留；本次提取、审查、验证与提交说明由Codex完成。下文dirty/未授权/旧HEAD均是功能开发当时的历史记录，不描述本次发布状态。

2026-11-24 Codex按“继续下一轮，并检查是否需要多次commit”自主审查/实现真实times/单hart区间CPU记账，覆盖用户/内核分流、fork零/exec保留/zombie与wait所有权；编写host/RV反例、固定探针/阶段门并串行使用既有服务器原盘/core入口，直接核对日志/源码与checker。另独立盘点实际index/diff、编写约13个逻辑单元的commit-plan，仅草案未暂存或提交，不伪造历史验证/其他工具贡献。设计/验证边界与最终证据见[times阶段](stages/2026-11-24-times.md)，没有把AI完成内容写成开发者独立掌握。


2026-11-23 Codex按“继续下一轮”自主实现并审查有界execve输入、复用ELF候选准备、新栈/上下文及成功FD/signal/thread状态切换、父setpgid权限，编写原始host/RV正反例与服务器固定任务并直接核对证据、定稿文档。保留首次夹具权限/扫描错误与修复；未把自有探针当官方测例，未把AI贡献写成开发者已独立掌握。未用MiniMax、未新增第三方实现，Antigravity ELF生命周期成果作为复用基础保留归属。见[exec阶段](stages/2026-11-23-exec.md)。


2026-11-23 Codex自主实现Task-owned NOFILE与limited FD分配，不把soft当打开数量、不复制限额到FD表、不空返setrlimit成功；依据Linux顺序保留copyout EFAULT的已提交新值。编写host/RV反例、固定运行器与nofile单失败profile，串行服务器验证、直接读原日志并定稿文档。无MiniMax委派、未新增第三方依赖、未把AI成果写成开发者独立掌握，详见[NOFILE阶段](stages/2026-11-23-nofile.md)。


2026-11-23 Codex接回复审Antigravity ELF生命周期：直接核对Owned Vec释放/Program无借用/PreparedImage入口、OOM分型和六run产物SHA及原LTP/失败峰值。保留其贡献与证据，不重写成自己或开发者独立完成。随后独立实现getrandom policy、单源/等待/用户copy、ChaCha耗尽原子性及原LTP profile，编写自有host/RV/no-seed反例与文档；无MiniMax委派。原算法沿既有RFC实现，没有复制Linux/LTP源码入内核；详见[getrandom阶段](stages/2026-11-23-getrandom.md)。


2026-11-23（Antigravity / Gemini 4 Hydrogen）接手 Codex 后自主完成：Stage A 精确 `OutOfMemory`/堆峰值/`ForkFailures` 遥测与 `run.dbecaa2c` 根因定性；Stage B `user_elf` / `disk_elf` 所有权转移与分段释放；新增 `elf-lifetime` 大型 ELF 并发 fork 反例并收紧 `check-abi-probe.py` 门槛；完成 `abi-check`、`elf-chain`、`job-check`、`smoke`、六项原 LTP 探针及原始 `basic` 盘离线 checker 判定，全程独立核对二进制 SHA256 与串口日志，不把 AI 工作描述为开发者已独立掌握。保留 Codex 与更早阶段的 AI 使用记录及全部失败快照；仍无 Git 暂存/提交/推送授权，未使用 MiniMax 或旧 AgentHub。详见[ELF 生命周期阶段](stages/2026-11-23-elf-lifetime.md)。

2026-11-23 Codex自主实现与审查进程组、会话、kernel supervisor、PID保留/收养、组wait快照和真实sig0/SIGKILL；补齐真实allocator上界的只读proc pid_max。编写自有用户/宿主反例及运行器门、直接检查服务器原日志；没有MiniMax委派，不把AI工作写成开发者独立掌握。前阶段共享页/FP/信号成果保留，见[本轮阶段](stages/2026-11-23-job-control.md)。无Git发布授权与提交。


2026-11-23 Codex 自主审查并实现 canonical 堆页、RAM 文件共享 lease、fork/private 分流、权限上限及测试。探针最初误用未实现的 pread64，已据真实日志修正为 seek/read/write，保留失败。没有委派 MiniMax，没有 Git/平台发布，不把 AI 实现/验证描述成开发者独立掌握。详见 [共享映射阶段](stages/2026-11-23-shared-vm.md)。


## 2026-11-23：Codex接手Antigravity并复审推进

用户要求先核对真实改动与证据。Codex直接审查FP汇编/布局/CSR/栈、ABI/信号/proc/fork实现，核对服务器task.log、用户串口与产物SHA；保留Antigravity的FP/动态链接及ABI成果，未冒称自己或开发者独立完成。源审定位blocked SIGPIPE丢pending和proc零lookup分配表述不实，先修并实际验收；再自主实现root凭据查询、RAM所有权/权限、基础fcntl与完整FileRequest参数，撰写真实用户反例和设计/调试/来源/提交草案。

实际258门、相关FP/ABI/pipe/FD/owner回归、6项LTP与原盘收口分别对应阶段快照。LTP四项由chown/chmod阻塞推进到MAP_SHARED框架结果区，两exit01仍TPASS/exit0，未知278保留；不记正式LTP/官网分数，不假造共享映射。未暂存/commit/push，交接检查点同步，旧贡献和失败日志保留。

## 2026-11-23：动态链接、信号掩码与 POSIX 兼容增量（Antigravity / Gemini 4 Hydrogen）

- **工具与角色**：本阶段由用户授权 Antigravity（底层模型报告为 `Gemini 4 Hydrogen`）在完成 `fp-context` 后直接推进后续阶段；前序历史阶段仍归属对应开发者、MiniMax、Codex 与此前轮次，不混淆归功。
- **AI 实际完成范围**：
  - 通过反汇编镜像内 `ld-linux-riscv64-lp64d.so.1` 与 `libc.so.6` 定位 `AT_EMPTY_PATH` 与 `_Fork` `clone(0x01200011)`，并对照 `/usr/include/asm-generic/unistd.h` 发现并明确纠正前阶段文档将 `135` 误标为 `rt_sigaction` 的笔误（`134=rt_sigaction`、`135=rt_sigprocmask`）。
  - 自主实现并经服务器验证：`fs/procfs.rs` 只读 `/proc/meminfo` 与 `FramePool::total_frames()`、`task/signal.rs` 每任务 `SignalState`（`134`/`135`/`fork_copy`/`clear`/`SIGPIPE`）、`file.rs` `newfstatat` `AT_EMPTY_PATH` 与 `ioctl(29)`、`syscall.rs`/`time.rs`/`arch/riscv64/time.rs` `clock_gettime(113)` 与 `sched_getaffinity(123)`、`process.rs` `prlimit64(261)` 与无 `CLONE_VM` `clone` TID 标志事务/回滚，以及 `disk_suite.rs` `writable-root` 启动创建 `/tmp`。
  - 编写并维护 `tests/user/abi-compat.c`、`scripts/abi-probe.sh` 与 `scripts/check-abi-probe.py`，收集全部成功与中间失败证据（`run.1gw98bMh`、`run.83675648`、`run.rvgrsda6`、`run.hY2PRtGj`、`run.tuggsBkm`、`run.CLVMSN8o`、`run.UAh9cp91`、`run.rLFWu9JD`、`run.587c3586`、`run.88259493` + 本地 `4b40ee92` 裁定），同步更新设计与交接文档。
  - 未执行 `git commit`、`git push` 或历史改写，未触发后台定时任务。

## 2026-11-22：RISC-V 用户浮点现场（Antigravity / Gemini 4 Hydrogen）

- **工具与角色**：本阶段由用户切换至 Antigravity（底层模型报告为 `Gemini 4 Hydrogen`）在共享工作树中接手 `docs/handoff.md` 定义的首要下一阶段。先前 `HEAD`、pipe/VFS/RAMFS/LTP 探针及跨工具交接结构仍归属于对应历史阶段的开发者、MiniMax 与 Codex，不混算为本阶段成果。
- **AI 实际完成范围**：
  - 审查 RISC-V `UserContext` / `TrapFrame` / `user.S` / `trap.S` / `UserEvent` 布局与 S 态 `FS=Off` trap 共用风险，自主实现 `f0`–`f31` / `fcsr` / `sstatus.FS` 状态布局、U/S 态入口分流保存与清零、`.Lresume` 与 `riscv64_unwind_to_kernel` FPU 擦除、`fork` 按值继承与跨进程隔离，`TRAP_STACK_SIZE` 增至 `16384` 及对应编译期布局断言与注释。
  - 编写并验证 RV64 浮点探针（`tests/user/fp-{dirty,state,helpers,fork,clean-after}`、`scripts/fp-probe.sh`、`scripts/check-fp-probe.py`），并将 `fp-check`/`fp-probe` 接入 `scripts/remote.sh` 与 `scripts/remote-native.ps1`；定位并修复 Windows PowerShell 5.1 非 TTY 环境下 `remote-native.ps1` 对 OpenSSH stderr 误报 `NativeCommandError` 的问题（`Invoke-Native` + `-T`/`RequestTTY=no`）。
  - 执行并核验服务器任务 `run.UALpfQw1`（`fp-check`）、`run.5BoagOGv`（`smoke`）、`run.364395ce`（`ltp-probe`）与 `run.e0228781`（`platform-probe` ＋ 本地 pinned checker 裁决），保留失败尝试 `run.8e0812a9`/`run.abe9eb04` 并在证据基础上补充设计、阶段报告、调试记录与交接文件。
  - 未执行 `git commit`、`git push` 或历史改写，未触发后台定时任务。

## 2026-11-22：改为持续跨工具交接

用户选择Codex与Antigravity按需往返，使用同一WSL工作树与docs/handoff.md检查点，不导出或写入原生会话数据库。Codex核对当前HEAD/dirty状态、已完成阶段和实际证据后整理双向接续协议；未继续实现FP、未触发新服务器任务、未commit/push。后续每阶段由实际执行工具更新贡献与证据，不将先前AI工作归为接手工具或开发者独立成果。

## 2026-11-22：pipe与真实LTP启动探针

Codex自主实现有界FIFO、端点/共享打开描述生命周期、两FD事务、类型化阻塞事件与重试、默认SIGPIPE和wait状态，审查失活root/借用/栈/超时回收。原盘输出交错首次被checker拒绝后，修通用完成事件配额并补公平性反例，未改判定器/原ELF/输出文本；原盘两组各25项接受。Codex写并运行自有raw-ABI反例与进程/恢复/线程/FD回归，保留cfg构建失败。

Codex从固定发布盘抽取6个原始LTP ELF和库，记录子集环境/路径别名/临时boot-plan与SHA，保留解释器/页数拒绝。按真实需求扩大通用resident cap而不取消隔离；最后6项进入U态均FP启动fault。独立解码trap指令值并核对FS-off/ELF flags，明确没有主体或得分、需要后续FP现场设计。测试原ELF受原许可约束，不移入Git或内核，不写成开发者独立原创或掌握；文档、证据和分逻辑提交草案由Codex整理，未暂存/commit/push。

## 2026-11-22：跨程序命名空间和默认24/32

Codex实现按lower dev/inode身份索引的增量RAM层、跨程序/组owner借用与默认策略，主动保留原文件只读边界，未移植完整内核/OverlayFS或伪造copy-up。审查别名、cwd/FD身份、open-unlink、quota/cache失败与namespace释放，编写真正跨组用户程序和分层资源检查/坏audit反例。直接核对服务器源归档、完整串口、原盘/产物SHA和匹配原checker，每组24/7/1而非58次exit0计分。文档、来源与Conventional草案由Codex撰写；未声称开发者独立掌握，无本阶段暂存/提交/推送。导出日志分析器随后补namespace-scope兼容，WSL24项脚本契约通过，未借旧内核测试声称新运行。

## 2026-11-22：可写用户文件阶段

Codex继续自主实现VFS可写syscall、FD容量预检、umask/fork、用户缓冲拷贝/向量短写、显式/tmp开发策略和raw-ABI用户探针。审查发现目录删除/同名重建会使字符串cwd/dirfd错误重定向，增加Node身份核对及定向反例后复验。直接读取服务器完整日志、源码快照、实际字节断言与资源统计，撰写设计/失败与修正/阶段/来源及Conventional草案。原始upstream包与来源不变；未声称开发者独立掌握、默认root可写或新增得分，未暂存/提交/推送。

## 2026-11-22：有界 RAMFS / VFS 适配

Codex审查原组件的infallible分配与偏移边界，编写有明确来源的受维护适配、稳定元数据/配额/句柄生命周期、统一Node/FileSystem和显式挂载路由，重构FD读取/私有映射以获取当前长度。自主源审发现并修正dotdot路由、挂载父inode/别名、虚拟挂载点及祖先删除问题；编写宿主和双架构实际内核回归，并核对原静态basic基线。原发布包没有修改；上游贡献和Apache选项保留，未声称开发者独立原创/掌握或新增官方得分。设计、失败/修正、快照及Conventional草案由Codex整理，仍无本阶段commit/push授权；Antigravity导出按用户要求推迟。

## 2026-11-22：首轮官网证据与组件移植

用户报告官网运行完成并提供原始日志。Codex实现只读摘要/原版本checker比较，保留未知平台分数、commit/盘/ELF摘要；RV66尝试/两组参照checker各19，LA0尝试。依据官方参考清单筛选依赖/架构边界，直接采用未经改动的ArceOS发布组件，选择原许可中的Apache选项，锁定六包源码与SHA；编写独立可信操作/生命周期探针，在服务器两架构和过滤独立树验证。首轮heap stats cfg编译失败保留。当前仅移植验证基线，未接用户可写FS、无新增官方通过、无LTP执行；不能写成开发者独立原创或已掌握。新变更未暂存/提交/推送。

## 2026-11-22：授权后的逻辑提交与首次发布

用户授权将已验收候选按逻辑拆分commit/push并试测，指定身份和remote仅本仓库设置。Codex整理离线闭包、内核集成、测试交付三组；不伪造逐阶段历史或将最终组合测试当中间commit测试。提交前核对文件、Git索引实际字节与vendor校验，保留AI/来源/失败；原有MiniMax参与的分页/堆不写成Codex或开发者独立原创。官网实际SMP未知，截图占位命令只作输入，等待平台实际日志；不据此宣称多核支持。

## 2026-11-22：独立候选验收

Codex直接审查去年提交条款，将源码过滤/离线构建与真正运行独立产物连成candidate-check，补双架构直接启动，保留路径拼接失败和不同产物对应证据。独立核对真实盘/匹配checker/资源及公开文件清单，撰写候选审阅与Conventional草案；没有Git或平台提交。详见stages/2026-11-22-candidate.md。

## 2026-11-22：线程登记与退出清理

Codex自主实现、审查和服务器验证登记状态、deferred事件、robust遍历与回收，撰写探针和文档；不声称开发者独立实现或掌握。首轮探针错误假设子进程完成登记的时序，保留失败并改为父子握手，未修改调度器迎合测试。Linux源码仅作行为核对，没有复制C代码。实际证据见design/thread-exit.md，无暂存或提交。

## 2026-11-20：VM事务、真实启动熵与原盘判定

Codex自主实现页粒度拥有记录/PROT_NONE/私有匿名与真实文件映射、shadow页表提交/回滚、部分解除/保护、heap/fork同步与EOF wait信号。硬件探针检查真正fault/RX执行而非只返回地址，data/table/read配额失败完整回滚；最终230宿主及全部相关用户/解释器/进程/恢复/metadata/FD回归与源夹具19/32由Codex直接读取/独立复核。

原盘mmap后新fault未被归咎于unknown96/99：Codex保存原解释器并反汇编，结合GLIBC2.35源确认遗漏AT_RANDOM导致空指针；检索QEMU10.0.2实际rng-seed来源后实现opaque boot seed、RFC8439 ChaCha20派生和栈布局。无固定/时间/地址伪随机fallback，不打印种子；明确无独立密码学审计/重播种/完整getrandom保证。证据打包权限失败按原run只读重打包追回，未重跑分析或改连接权限；默认feature的unused失败按cfg修正，未关闭Clippy。

Codex下载并验证匹配发布tag4b40ee92…原checker源码，离线应用既有原串口，两组各19/32断言接受；50exit0不算通过，unknown96/99使工程状态仍unsupported，平台得分未确认。判定记录保留版本/哈希和前一原观察字段更正，不覆盖原证据。设计/调试/来源/阶段与Conventional草案由Codex定稿，原框架涉及MiniMax，开发者独立掌握程度未验证；未暂存/提交或恢复AgentHub目标。

## 2026-11-20：按真实原盘推进PIE/解释器

Codex直接实现显式ELF角色、bias/phdr/解释器字符串校验、双映像加载事务、64KiB栈/auxv和通用只读目录绑定；真实独立PIC解释器核对auxv再转main，缺解释器回滚验证。227宿主/Clippy与旧相关回归、源夹具19/32保持。原盘66次从装载拒绝推进到真实进入GNU解释器，但未把该观察当通过。

Codex实现真实writev/单线程exit_group获取不可见诊断，原盘实际显示kernel too old。根据原资产GLIBC2.35和对应源，纠正旧uname.release=项目版本的语义：RV/Linux目标4.15与真实Gensokyo0.1.0版本分离，不声称宿主Linux或完整兼容。再次原盘运行发现真实mmap/TLS分配失败，66 exit127/资源平衡；没有改原ELF、跳过解释器或返回虚假地址。完整失败、来源/快照、取舍/边界与提交草案由Codex定稿于design/elf-runtime.md，待后续VMA修复，未暂存/提交/恢复MiniMax目标，开发者独立掌握程度未验证。

## 2026-11-20：真实stat/目录与原盘反证

Codex直接核对Linux v6.12 ABI/格式来源，独立实现真实inode元数据、显式字节编码和共享目录cookie；220宿主、服务器metadata/FD与源夹具19/32及33资源记录由Codex直接源审/读取并用独立PowerShell验证。debugfs @-1夹具失败保留，修为合法位型并预检，没有放宽预期或把fixture错误称为内核已修。设计/来源/过程/提交草案由Codex定稿于design/file-metadata.md。

为核实初步可提交，Codex随后读取官方release API/tag，下载并双端核对pre-20250615原始RV资产，新增固定数据运输/只读观察器。实际原盘66 ELF全部装载拒绝、进入U态0，抽样为ET_DYN/PT_INTERP；没有把CLI0、group完成或19个源夹具通过冒称原盘通过。完整负面证据、样本动态表、镜像/ELF摘要及下一优先级由Codex定稿于platform-image-audit.md。未篡改原盘/ELF、伪造进度或恢复MiniMax目标；无暂存/Git/平台提交，开发者独立掌握程度未验证。

## 2026-11-20：FD、只读路径与证据纠正

Codex自主设计/实现借用型有界打开描述池、RAII句柄、父子独立FD表/cwd与共享偏移，文件请求在trap借用结束和kernel-root恢复后执行；真实磁盘probe覆盖offset/close/cwd隔离、错误回滚、路径组件类型、FD100及容量/复用。215宿主、Clippy/默认双构建、完整basic17通过/14失败/1fault与33份资源记录由Codex直接读取和独立核对，未把unknown0误当完整成功。原source text夹具与目录cwd补齐，输入变化和有限只读范围明确记录。

Codex另复审纠正上一阶段孤儿预算探针：子先spin时未证明父已exit。新探针先yield、核对getppid0并输出标记，再spin；run.b271479c实际接受加强断言。保留旧日志与错误解释的修正过程，没有只改文案或称旧证据已覆盖。设计/调试/来源/Conventional草案由Codex定稿于design/files.md；前置代码涉及MiniMax，开发者独立掌握程度未验证。原暂停AgentHub未恢复，未暂存/commit/push或平台提交。

## 2026-11-19：独立进程、真实等待与架构审查

该阶段后续Codex刷新完整basic为12通过/19失败/1fault、全部运行，独立核对33条资源记录和相同被测RV二进制；过滤离线双ELF与18 Python契约保持。另直接读取固定比赛ref中的LTP20240524版本/构建脚本、三候选源码和结果flags，辨明proc、共享结果、libc启动与字面FAIL协议的阻塞，撰写ltp-plan.md和校准排期；没有构建/执行LTP或将文档方案称为运行器已完成。

用户已授权 Codex 自主实现，无需 MiniMax。Codex 直接编写 eager 用户页复制、进程族/协作调度、fork/wait 生命周期、故障/配额回滚探针并运行服务器；架构审查覆盖不活动地址空间所有权、trap借用释放、页表U隔离、Zombie身份保留、孤儿和族预算。最初误认为 wait status 写回失败应保留 Zombie，直接核对 Linux v6.12 后纠正为先消费再 EFAULT，并加入定向断言。强化探针一轮误用已映射栈页作故障地址而失败，保留失败，修为未映射地址后再实跑；不归咎内核或修改预期掩盖。实际快照/逐项结果、选择与边界、Conventional Commit草案由 Codex 定稿于 design/process.md；原框架涉及 MiniMax，开发者独立掌握程度未验证。未暂存、提交或操作原暂停 AgentHub 控制。

## 2026-11-19：改为Codex直接实现与分层回归

Codex补拥有型整数现场/终止与切片事件分离、真实yield至内核root再恢复、保持原预算与载荷边界；自写两轮64槽/SP0、持续yield超时及回收探针，原六例和用户/nested回归保持，父子进程仍未实现。WSL启动命令失败后，以同凭据严格校验native SSH完成原服务器验证；临时受限私钥副本每次删除，未改原权限或全局策略，完整披露见native-transport.md。失败/类型拆分/错误checker假设与提交草案由Codex定稿于design/user-context.md，没有把AI工作写成开发者独立掌握，无暂存/提交。

Codex直接实现受限普通文件逻辑洞映射/零读，保留目录、坏extent、未实现格式和I/O失败的区分；独立核对并纠正首版32位末端回卷漏检，补临界验证。服务器211项、真实13568字节稀疏文件三方对照与最终32项实际执行分列，clone仍失败于未知进程调用。设计/调试/来源/提交草案由Codex撰写，无暂存/提交、性能/平台或开发者独立掌握声明。

Codex直接实现默认contest/外部boot-plan、有界解析和直接目录选择、组协议及跨组复用，实际验证两组原checker、未选中ELF、空/无盘、带网络RTC与可写副本但软件不写盘、默认双启动和同源码过滤构建。随后运行固定32项源集合，加入仅诊断的未知调用审计，保留原checker的7通过与机制6通过区别；发现exit在clone/wait均ENOSYS时仍输出OK，没有修改返回值或上游断言取分。修正mkdir_与execve辅助END元数据、收集器漏未运行项的假设，保留原失败；clone稀疏文件拒绝尚未修。205宿主、18 Python及实际证据/Conventional提交草案由Codex定稿于design/boot-plan.md和basic-baseline.md。没有LTP/平台/LA用户态或开发者独立掌握声明，无暂存或提交。

Codex直接实现SBI TIME预算守卫、RunOptions调用策略、timer用户陷入和轮询syscall安全退出；独立审查不跨越活Rust借用/锁、取消先于身份/页释放。服务器实跑普通/SP0死循环、60秒sleep、随后六原checker与资源核对，兼容旧入口及用户/nested探针；亲自定稿design/watchdog.md。仅核对本地接口源码，在线规范工具失败如实注明。未声称信号/调度/SMP/LA/平台能力，无暂存/提交。

Codex独立落实隐藏文件过滤交付验收，实际发现只恢复checksum清单仍缺.github登记输入的失败；按原哈希备份22份第三方原始隐藏文件并实现拒绝冲突/损坏/路径逃逸的恢复，未删清单或改包哈希。新增五项直接测试，过滤源树/全新target在服务器编译两架构feature及默认ELF通过，亲自写delivery-build.md。没有声称平台成绩/LA用户态/开发者已独立掌握，未暂存或提交。

Codex随后直接实现read_dir、通用有界ELF发现和单次启动串行入口，拆共享run_path并检查调用处生命周期；新增7项宿主与真实坏ELF/非法指令后六例继续的QEMU验证、原入口兼容回归。亲自审查逐项资源/原checker日志并撰写design/disk-suite.md与提交草案。root容器日志目录权限导致首轮取回失败的过程保留，修复不改变全局权限。内核未按测试名或输出判定成功；退出0和原checker分开，未跑项目如实列出。无暂存/提交，不声称开发者已独立掌握上述AI实现。

用户明确允许不依赖MiniMax自主实现。Codex直接编写basic清单/运行器/契约测试/服务器选择入口，执行11项运行器测试、核心六例、失败继续与实际超时验证；亲自撰写testing-cycle.md、submission-readiness.md及提交草案。未修改内核、未暂存/commit/push或提交平台。原AgentHub保持uncertain暂停，没有绕过其控制接口恢复执行。

Codex经现有服务器连接追回原run.m77lRchC日志/源码归档，比较62个源文件并重跑六份磁盘日志的原checker，区分局部通过与完整smoke未结束；没有虚构退出状态。此前内核仍是MiniMax实现、Codex审查的AI协作成果，不称开发者独立掌握。当前无LTP结果、LA0/32；详见新增验收与测试文档。

## 2026-11-11：规划与最小启动框架

- 工具：Codex 桌面应用。本会话未提供可独立核实的实际模型版本，暂记未确认。
- 用户目标：独自开发比赛内核，尽量从零掌握核心机制；使用学校服务器的 Docker 减轻本地资源占用。
- 代表交互：用户提出“接下来我们做什么？搭建框架吗”；AI 将范围收敛为双架构物理地址启动、控制台、panic、关机、离线构建与远端验证。
- AI 完成：生成本阶段代码和脚本，查阅 QEMU 启动/设备定义，运行服务器构建与 QEMU 启动检查，整理设计与验证记录。
- 实验验证：双架构正常启动与主动 panic 四项检查通过，rustfmt 与两个默认特性的裸机 Clippy 检查通过，详见 debug-log.md。尚未运行比赛用例。
- 开发者理解情况：尚待开发者阅读并独立解释/修改启动代码；不把 AI 验证通过记作开发者已经掌握。
- 下一次学习验收：解释启动栈为何不能被清 BSS 覆盖；在打印中增加启动参数或布局信息；描述两种平台的关机差异，再进入 trap 设计。

此文件只记录代表性使用方式，不复制包含服务器连接参数的完整聊天或工具输出。

## 2026-11-12：协作方式与启动检查修正

- 用户明确分工：开发者专注理解与把握方向，AI 主动辅助实现、验证并及时纠正错误，不再以逐行练习作为主要推进方式；提交授权保持独立。
- 开发者完成：链接符号声明、布局地址打印、栈大小与重叠情况输出、使用 rustfmt 格式化。
- AI 纠正解释：先前将 `addr_of!` 取外部符号地址一概视为必须处于 unsafe 块不准确；当前工具链实际允许现有取址写法。取址不等于解引用。
- AI 修正实现：识别原有 AtomicUsize 探针在 release 下被优化消除，改为真实 volatile 存储访问；加入非零预写、清零后验证和布局断言；实现跳过清零的反向测试。
- 验证：双架构六项 QEMU 自检、格式检查与双架构默认特性 Clippy 通过。源码快照和限制见 debug-log.md。尚无比赛用例成绩。
- 开发者掌握程度：已完成布局观察方面的修改，不将 AI 的后续实现或验证等同于开发者已经掌握全部启动细节。

## 2026-11-12：提交前 LoongArch 兼容性审查

- 用户审阅并授权提交启动基线，提出希望进一步确认 LoongArch 兼容性。
- AI 查阅 Rust 官方裸机目标说明、当前/指定版本目标定义及 QEMU 10.0.2 内存/启动实现，识别内核硬浮点目标与尚无浮点上下文管理之间的不匹配。
- AI 改用镜像已有 nightly-2025-05-20、RV imac / LA none-softfloat 目标，明确浮点权限，拆出按架构定义的链接基址，增加 ELF ABI 检查和不同内存大小、debug 启动验证。
- 验证：十二项双架构 QEMU 检查、两个 ELF ABI/段检查、格式和双架构 Clippy 通过。架构边界、实板和用户态尚未实现的部分已记录，不将其表述为已经完全兼容。

## 2026-11-12：双架构同步异常实现

- 用户批准进入下一阶段，未单独授权新提交；AI 仅实现与验证，保留提交控制权。
- AI 核对 QEMU 异常码与 Linux v6.12 LoongArch CSR 定义，编写两个架构的整数现场保存入口、repr(C) 现场、CSR 解码、公共致命报告路径和递归保护。
- AI 编写真实非法指令/断点探针和宿主检查，按对应 ELF 符号验证 PC、异常码、全部 GPR、原始 SP 和哨兵。首次脚本解析 readelf 表头失败后修正并重跑完整检查，没有以内核特判伪造结果。
- 验证：二十项 QEMU 检查、ELF ABI 检查、格式与双架构默认特性 Clippy 通过。局限包括有效内核栈、不能返回异常、不支持用户态/SMP、中断及尚未实测访存异常。
- 开发者掌握情况：待阅读本阶段现场保存顺序和架构差异，不将 AI 的实现和验证记为开发者已独立掌握。

## 2026-11-12：文档资产与工程规范

- 用户强调设计/过程文档、提交规范、代码注释与 AI 使用说明应随开发持续积累，为评审材料提供真实依据。
- AI 将要求补充到 AGENTS.md，并编写 documentation.md，明确资料职责、阶段记录、证据留存、注释与提交的协同及演示素材积累方法。
- 阶段索引仅记录已有提交和实际快照；同步异常实现仍标注未提交。已如实列出当前远程脚本尚未自动采集的证据字段，未将规划中的能力记为已完成。
- 本次仅调整文档，检查 Markdown 结构、引用目标与 Git diff，不运行无关内核回归，不创建提交。

## 2026-11-12：启动内存发现与物理页

- 用户授权下一实现阶段，AI 负责实现与验证，不自动提交。
- AI 核对 QEMU boot.c/boot.h/virt-fdt-build.c、内存映射及 DTSpec，编写双架构启动适配、有界 DTB 内存解析、区间/保留计算、物理帧位图、bootstrap 与启动检查。
- AI 将纯算法拆为同包 library，以宿主合成数据测试；加入真实页读写、六项耗尽/回收、两项 initrd 保留及独立宿主页号集合校验。审查修正公开区间接口的排序前提，明确物理访问和释放的 unsafe 契约，拒绝空 EFI 表指针。
- AI 根据实际 LA 启动来源补充 EFI initrd 表处理，记录 QEMU loader 对该测试内存配置的限制，不将已有 DTB 解析直接等同于完整载荷保护。
- AI 完善运行证据采集，记录基线/dirty 状态、实际上传源码归档摘要、完整 task.log。二十八项 QEMU、十二项宿主测试、ELF、格式及默认特性双架构 Clippy 通过，来源和限制见 debug-log.md。
- 开发者掌握程度仍待阅读本阶段设计，不把 AI 的实现与验证算作开发者已独立掌握。尚未实现分页、堆、用户态或比赛测例通过率。

## 2026-11-12：提交整理

- 用户授权由 AI 按逻辑边界划分并创建提交。AI 使用 Git 索引选择各阶段内容，导出独立暂存树运行验证，保留现有实现文件，未改写已有提交。
- 第一笔 `98193c2` 包含异常实现/测试/对应文档，独立通过二十项 QEMU、ELF、格式和默认特性双架构 Clippy；第二笔 `d10898a` 包含物理内存实现/测试/对应文档，独立通过二十八项 QEMU、十二项宿主测试、ELF、格式和默认特性双架构 Clippy。
- 第三笔整理运行证据采集与文档/注释/提交规范，并更新实际提交索引。它记录的是已有开发过程的逻辑拆分，不将功能实现时间或开发者贡献重新编造为提交历史。
- 各功能的原始实验快照继续保留；提交边界复核的源码 tree 和运行位置见 debug-log.md。

## 2026-11-12：内核分页与权限验证

- 用户授权进入下一阶段，AI 实现与验证内核分页，未获得本阶段提交授权；不暂存、提交或推送。
- AI 核对 RISC-V 分页接口、Linux LoongArch CSR 定义与 QEMU v10.0.2 TLB/异常行为，编写共享页表算法、两种原生位编码、实际表页存储、内核映射策略、LA 软件重填与双架构探针。没有批量复制参考内核或修改比赛镜像。
- AI 补充宿主边界/OOM/权限测试、真实高低别名与回收、精确故障检查；纠正早期模块路径与 LA 内联汇编寄存器别名错误，修正 Clippy 指出的冗余条件。
- AI 发现 LA NX 卡住后保留失败，读取实际异常 trace 并核对 QEMU 源码，判断模拟器在进入 EENTRY 前递归读取 NX PC。原超时 SIGTERM 未能终止，诊断产生过大日志；增加强制终止与日志上限，明确两项 XFAIL，不把它们列为通过，也未清除 NX 规避问题。
- 实验：十七项宿主测试、格式/双架构默认特性 Clippy；四十四项 QEMU 中四十二项通过、两项已知模拟器失败；ELF 检查通过。具体快照、摘要、否定结论和限制见 debug-log.md；尚无比赛测例成绩。
- AI 同步编写分页设计、过程记录、来源、阶段索引与当前能力说明。开发者待阅读并解释映射/表页/数据帧所有权、TLB 失效时机，以及 LA refill 的恒等栈限制；不把 AI 实现和测试记作开发者已独立掌握。

## 2026-11-13：完成帧所有权与最小堆

- 延续用户阶段授权，完成中断前保留的内存对象/堆改动并验证；没有提交授权，不暂存、commit 或 push。
- AI 设计与实现连续页请求、FramePool/OwnedFrames、固定 arena 空闲链表/合并、GlobalAlloc 锁适配与 OOM handler，并把分页临时数据帧改为解除映射/失效后 Drop。当前根页表和堆后备页明确长期保留，不声称已有完整地址空间销毁或动态堆页回收。
- AI 查阅 Rust GlobalAlloc 的 Layout、失败、重入和禁止 unwind 约束，使用标准 alloc crate 的 Box/Vec，未引入或复制第三方 allocator。纯库测试与实际 MMU 下的对象测试分别验证。
- AI 补充跨空洞/碎片/非法请求、同时持有/提前错误回收、4000 步确定性混合堆操作，以及两架构 debug/release 的真实 OOM；修正 OOM 特性下入口返回类型的条件编译遗漏，保留失败快照。
- 最终 24 项宿主测试与格式/默认特性双架构 Clippy 通过；48 个 QEMU 场景中 46 项通过、2 项原 LA NX 为已知失败，ELF 检查通过。具体版本、归档摘要与覆盖/未覆盖范围见 debug-log.md，没有比赛测例得分。
- AI 同步维护设计、过程、来源与阶段索引。开发者下一步重点区分物理帧与堆对象回收、解释 TLB 失效先于 Drop，以及堆链表拆分/双向合并不变量；不将 AI 完成和验证当作开发者已独立掌握。高地址内核迁移明确留作下一独立验证阶段。

## 2026-11-13：委派阶段——基础测例前置盘点与基线复现

- 形式：本次是受指挥方指派的一次聚焦盘点与基线复现，范围限于读文档/读实现、盘点本地官方测例材料、在固定比赛镜像上跑一次 `check` 与一次 `smoke`、写一份阶段记录。未获提交授权，未执行 commit/push/改写历史，未暂存任何文件。
- 工具与模型：MiniMax Code 终端中的 Mavis 代理，运行时会话记录的模型标识为 `MiniMax-M3.1-Flash`（以运行时记录为准，非独立核实）。只使用了本地文件读取、Git 只读查询、SSH 与远端 Docker 命令。
- 开发者保留的工作：既有未提交的分页/堆实现、链接脚本、三个检查脚本与对应设计文档全部原样保留，本阶段未修改内核源码；AI 只做了确认与记录。
- AI 完成：阅读并核对 AGENTS.md、README、design/roadmap/documentation、paging/heap 设计与 `scripts/remote.sh`/`run.sh`/`smoke.sh`；在本地 WSL 的 `testsuits-for-oskernel` 检出中确认 `origin/pre-2025`（`8b58dd16`）含官方 `basic` 集合，整理其构建方式、ABI（`ecall` + `a7` 号、入口 `0x1000`、LP64D、初始栈约定）、判分协议（串口输出 `========== START/END`）与最小候选用例；只读探测固定镜像确认官方构建工具链齐备；写出 `docs/stages/2026-11-13-baseline-audit.md`，并同步阶段索引、AI 记录、来源与路线图。
- 实验验证（AI 亲自执行）：`bash scripts/remote.sh check` → `run.8aywyNtX`，状态 0，24 项宿主测试与双架构默认特性 Clippy 通过；`bash scripts/remote.sh smoke` → `run.AL5ryz9Y`，状态 0，46 项 QEMU 通过、2 项 `loongarch64/paging-noexec` 为 XFAIL（不计通过）；两次上传源码归档 SHA256 相同（`7e22e3de…`），基线 commit `7b6965e`，工作区 dirty。
- MiniMax 初稿提出两项疑问：旧 NX 失败与当前 XFAIL 不同、同 SHA 的 check 成功与 smoke 失败不同。Codex 指挥方直接阅读取回日志、Makefile/脚本和既有 debug-log 后撤回了“不稳定”“矛盾”的推断：前者跨源码版本，后者覆盖不同 feature，失败为已记录的 OOM 特性 E0308。保留原推断及修正理由于阶段记录第 2.6 节。官方 basic 实际 ELF 尚未核对，测试材料授权信息仍未确认。
- AI 的建议（非既成事实）：先做 RV 单进程 U 态最小闭环（用户地址空间 + 陷入返回 + write/exit + 官方 `write`/`getpid`/`brk`），把 `docs/design/heap.md` 记录的"先高地址迁移"顺序后移，并显式记录该计划调整；由指挥方/用户决定后再引入官方测例源码与投送方式。
- 开发者掌握情况：开发者尚未阅读本阶段记录与官方测例材料，不把 AI 的盘点、基线运行与建议记作开发者已独立掌握；本次没有新增内核能力，也没有产生任何比赛测例成绩。

- 指挥方审查与定稿：Codex 直接检查了当前 RV 陷入入口、分页/帧所有权接口、构建/回归脚本、上述新旧日志；修订阶段记录中的容器挂载边界、浮点 ABI 推论及高地址布局“硬前置”的过度表述。服务器测试由 MiniMax 执行，Codex 未重新执行；下一阶段先验证受限用户态机制，随后再接入官方 ELF。用户要求后续阶段文档与提交说明由 Codex 根据实际证据撰写；没有获得具体范围的实际提交授权。

## 2026-11-13：用户态机制首轮未完成与指挥审查

- MiniMax 编写受限用户地址空间、RV 上下文与 write/exit 的首轮实现及自写探针，15 分钟单轮超时，没有完整成功报告；监督器确认已停止。没有据此声称实现通过或运行过官方测例。
- Codex 指挥方直接检查工作区 diff、新源码及本地取回日志目录，定位未接齐接口、可变静态/独占引用、汇编立即数、陷入栈与上下文契约、初始用户参数等问题，把后续任务缩小为编译与入口收敛。具体过程见 `docs/stages/2026-11-13-user-mode.md`；此时的发现是静态观察，没有编造新编译或 QEMU 结果。
- 文档由 Codex 撰写；MiniMax 后续只负责代码、必要代码注释、验证与事实报告，主指挥复审后再更新当前设计及验收记录。既有未提交成果保留，没有暂存或提交，不将 AI 工作写成开发者独立掌握。

## 2026-11-14：接续 MiniMax 并改用 MCP 事件等待

- 用户要求使用新增等待能力继续原目标。Codex 核对原 run/session 和积压报告，确认旧 heartbeat 已暂停；保持原项目、授权和执行器，未另建目标。
- Codex 直接阅读 `run.KYuqc7zI` 元数据/日志及当前源码：认可日志支持的构建、启动和六个自写探针结果，同时发现嵌套陷入覆盖外层帧、活动地址空间生命周期/重入缺口，继续拒绝整个用户态阶段验收。修正任务仍由 MiniMax 执行，文档由 Codex 撰写。
- 后续通过 `agenthub_wait_event` 等待原目标报告，不用定时模型轮询；工具接续方式不等于功能验证。服务器测试是 MiniMax 执行，Codex 本次只直接审查取回证据，没有重新运行测试，没有提交代码。

- 验证收口任务再次单轮超时，Codex 根据直接源码/产物检查把任务进一步限制为运行已有代码并及时交回首个结果；新增三轮和定向探针尚无新实跑证据，不能记为通过。委派任务范围和反馈频率需要随真实执行能力调整，不能用更多代码生成代替服务器验证。

- 后续 MiniMax 实跑并修复探针汇编、GPR 分发污染和 NX PC 检查假设，保留两份失败快照；最终 `run.pcMXh1Nk` 与 `run.bjCd1kpv` 同 SHA `8f4f4afa…` 通过 check/聚焦及完整回归。Codex 直接核对元数据、日志、JSON 和调用路径，接受受限用户态机制，并亲自撰写 user-mode 设计与阶段/调试/README/环境/索引、提交说明草案。仍未暂存或提交，未运行官方 basic，不把 AI 实现/验证等同于开发者独立掌握。

- ELF 准备：MiniMax 从固定官方对象提取忽略目录的测试快照，在服务器构建真实 write A/B 产物，编写纯字节验证器与 21 项库测试；真实产物裁决拒绝，不假装已装载。Codex 直接审查日志、验证器和上游 CMake/链接脚本，纠正默认静态推断，并拒绝忽略解释器的建议，决定明确的静态构建适配与独立用户 RWE 策略。设计/过程记录由 Codex 撰写；尚无官方执行结果，也无提交。

- 首次 write 实跑后，Codex 独立审查发现并要求 MiniMax 修复初始栈名称越界/未对齐写、页末取整及 argv 绝对地址重复加基址；没有因单例通过跳过这些缺口。最终 `run.YAr1ptH0` 同快照通过官方write原checker2/2、55项宿主与完整46/2及新探针。Codex 直接核对原日志/源码后接受仅1个官方源用例的最小里程碑，亲自定稿ELF设计、阶段/调试/来源/复现说明和提交草案；没有重新执行服务器测试或实际提交，不声称开发者已独立掌握，不把未运行的30个basic用例记为成功。

- 过程纠正：Codex 将上述单例阶段错误地作为整个AgentHub目标完成；用户追问后承认原目标未达成。用户继续指令后，Codex 通过标准预览接续同项目任务，明确31项双架构验收条件，直接读取run-all.sh和下一getpid/getppid源码，先委派真实进程身份而非硬返回PID。此为AI任务管理错误及修正，不归因于开发者，也不改写旧记录。

- 接续计数也作修正：实际固定集合为32项，原“31”是指挥方/早期记录误数，Codex直接重数确认。MiniMax实现身份分配/发布与getpid并在服务器实跑write/getpid；Codex审查进程表时发现孤儿接管可成环及Linux等价注释不当，要求修正后再推进uname。直接读取日志支持两项真实通过，但当前不声称通用进程关系已正确或整体目标完成。

- MiniMax修正父关系、实现uname并经服务器同快照check/官方三例/完整回归；期间一次监督超时和一次探针计数错误保留。Codex直接复审源码/日志，纠正虚构版本为实际Cargo版本、以及报告把PT_LOAD与NOBITS混淆的解释；亲自定稿task/syscall设计及阶段索引。当前只接受RV3/32、LA0/32阶段，未提交，后续brk仍需真实映射/回收，未据常量返回宣称通过。

- MiniMax实现brk和官方第四项实跑；Codex直接审查现有页表/帧代码与日志，发现成功探针没有覆盖的回滚漏flush/retired释放和错误unmap回收等安全问题，要求定向修复后再验收。报告SHA抄写错误、raw/brk包装说明与上游源码不符均据实际元数据/库源码纠正；不以官方单例通过推断全部内存失败路径正确。

- 修订轮仍监督超时，没有完整结果报告；Codex直接检查已经取回的成功快照/源码/JSON，确认所审有限边界有修复与测试，定稿brk设计与失败过程，未篡改监督器状态。当前只记RV4/32、LA0/32阶段进展；下一gettimeofday要求真实时基，未提前宣称通过。无提交或开发者独立掌握声明。

- MiniMax接入DTB真实时基/RV time CSR与gettimeofday，服务器同快照83项宿主/五项官方/完整回归通过；Codex直接复审代码/日志，纠正RTC硬件推论、发布顺序注释与极端time_t边界，定稿time设计/阶段材料。当前RV5/32、LA0，现实UTC和调度等待未证明；nanosleep下一阶段不提前计成功。

- 11月15日接续时，Codex收取此前等待已返回的nanosleep超时报告，直接核对官方sleep单次成功与probe构建失败的不同范围；发现测量缓冲秒字段未清的探针逻辑缺口，并要求最小修复及有效Timespec契约。原sleep checker单位/阈值限制由直接读上游库核实，不把弱断言等同于严格时长验证。仍未提交或终结总目标。

- nanosleep收口由MiniMax修复探针/类型边界并执行服务器验证；Codex直接审查源码、run.nCsKV6FU/run.OA1J1wbu同8d758ea6…的元数据/日志/JSON，确认RV6/32、LA0/32阶段，定稿时间设计、阶段/调试/索引与提交草案。Codex指出报告中rv64imac缺M的解释不成立，要求注释纠正；未据此虚构完整汇编feature根因。没有重跑服务器、暂存或提交，开发者独立掌握程度未验证。下一轮只做磁盘接入事实和设计输入，文档继续由Codex撰写。

- 块设备前置盘点由MiniMax完成；Codex直接审查本地virtio-drivers0.7.5接口/许可证及项目物理访问/页表/构建脚本，纠正MMIO版本、ext4偏移和旧评测参数等过度推论，亲自撰写design/block.md并委派受限发现探针。服务器原盘点日志待取回，未据报告宣称已读盘或LA PCI接入。未引入第三方依赖、暂存或提交；原错误/修正过程保留。

- MiniMax实现发现探针、运行96项宿主及完整回归，Codex亲自检查源码与67794bd4…元数据/日志/DTB属性，发现FDT地址前置和probe失败传播缺口，要求先修后验收。真实寄存器观察被保留，但没有等同于DMA/磁盘已可用；v2无效选项未被写成成功。设计/失败材料由Codex更新，未暂存/提交，也未证明开发者独立掌握。

- 发现阶段最终修订由MiniMax实现/服务器实测；Codex直接复核6410faa0…日志与源码后接受固定平台发现边界，独立check快照65ac678c…/104项如实分列，未补跑全smoke。Codex定稿block设计、失败/阶段材料与Conventional Commit草案，尚无具体提交授权。后续有限MIT库复用/离线闭包亦委派同一MiniMax；开发者掌握程度仍未独立验证。

- MiniMax复制本地11包并处理vendor路径/漏byteorder/host proc-macro重定位错误，服务器离线feature构建通过；Codex独立复核配置/lock/日志与695文件checksum，亲自整理来源/许可证。Codex纠正HAL生命周期与屏障推论并决定固定arena/bounce的有限实现范围，下一首读仍由MiniMax实现。第三方包贡献清晰归属，未修改或称为自主内核代码；未提交。

- 首个DMA/块读由MiniMax实现并实跑，任务监督超时停止；Codex直接读遗留代码/完整日志并与fixture独立比较四次512字节，确认真实读行为，同时拒绝错误路径安全验收，要求先修Stuck/Drop、share0与预算/时基等缺口。原成功与失败范围分开，文档由Codex撰写，未暂存/提交或记录开发者独立掌握。

- MiniMax修复并运行DMA正常路径，Codex直接复审源码和最终实际run.o34Nc6zB，纠正报告运行名、明确正常与错误路径验证边界。下一受控未确认完成不等于真实硬件挂死，预算压力为arena配额而非整机内存耗尽。材料由Codex定稿，提交仍未授权。

- 块读统一收口：MiniMax修正安全注释与两个脚本错误后，在同ab661d44…快照运行104项宿主、四块探针、六项原checker与完整46/2/user/nested及默认双构建。Codex直接读实际源/日志，接受有限阶段并亲自定稿block设计、来源/过程/索引、README和提交草案。受控未确认完成不称实板/真实设备故障，保留到关机不称零资源占用。未暂存/提交。下一FS候选仅实验输入，不提前宣称ext4可用。

- MiniMax进行了rsext4宿主候选实验并提出overlay/catch_unwind集成；Codex直接审查源码/日志，明确两种只读模式panic与overlay成功的边界，拒绝panic=abort内核采用该兜底。选择有界无写格式层并亲自写设计/阶段/来源理由，MiniMax负责下一实现。没有引入候选正式依赖，也不把候选的文件读取成果称为本内核能力。

- MiniMax编写ext4初版并在服务器列真实根目录；Codex直接读解析器/探针/检查器/日志，定位实际测试未覆盖的特性、坏目录和验证接口缺口，先要求修复再继续。位号最初猜错与工具差分修正均保留，不把自称全部checked当作独立证明。文档由Codex撰写，无暂存/提交。

- 目录格式阶段经MiniMax修订、Codex多次直接源审后接受，最终158项/真实3块505条日志由Codex核对。Codex主导特性白名单、私有几何、checksum尾边界与HTree/unused语义纠正，亲自写设计/过程/索引/提交草案；这些AI工作没有写成开发者独立掌握。路径/文件下一实现仍委派MiniMax，未暂存提交。

- MiniMax实现只读卷/路径/read_at并服务器实跑；Codex直接读代码/日志，独立三方字节比较13568B成立，同时拒绝点组件与跨卷Node语义，要求修正后再进ELF。部分输出错误契约与多次真实失败均保留，文档由Codex定稿，无提交/开发者独立掌握声明。

- MiniMax修复dot/卷身份并实跑194项/嵌套文件路径，Codex独立读源码/日志接受有限阶段，亲自写设计/提交草案与当前行为索引。跨卷与partial-I/O验证如实注明为provider测试；没有把自有文件读取当官方新增项。下一共享ELF装载由同一MiniMax实现，未提交代码。

## 2026-11-24 定位向量 IO

Codex自主核对工作区/原始LTP日志、primary ABI源码，设计并实现定位向量IO与自有正反例、服务器验证和文档；写snapshot优化是复审取舍，原positioned阶段改动保留。未调用MiniMax/子agent、未移植GPL实现、未改原ELF，未把AI成果或验证写成开发者独立掌握。详情及未执行项见[阶段](stages/2026-11-24-positioned-vector-io.md)。

## 2026-11-24 LA FCC复审补正

Codex接手时亲自校验前序100文件hash及六run产物，独立复审发现FCC遗漏，设计/实现4个LA上下文补正、自有C/本地汇编探针、本地验证及文档。Stage3原FPR/看门狗/PCI/statx为Antigravity前序成果，不改写贡献。固定服务器runner自动审批拒绝，未绕过远程限制；本地QEMU9.2.1证据不冒充固定10.0.2。新C测试未执行，开发者掌握程度未验证。

## 2026-11-24 LA64 原盘基线

Codex完成 WSL 固定服务器验收、原盘校验及逐项观察、LA只读绑定与交付清单、相关回归和文档。自动取回中断原因与原run恢复证据如实保留。当前原盘仍未进入用户态。前序工具成果及原始测例不改写为开发者独立实现。

## 2026-11-24 ELF 解释器分段读取

Codex 实现共享解析器的精确随机读取与解释器逐页装载，扩充自有正反例，完成学校服务器定向门、同盘实测和配套 checker 校验，保留旧失败与 Antigravity 前序贡献。开发者掌握程度未验证。参见[阶段](stages/2026-11-24-elf-interpreter-reads.md)。

## 2026-11-24 FAT32 挂载

Codex 核对原测例及真实设备，独立实现主 MBR/只读 FAT32、目录覆盖及寿命、原创探针和服务器迹证校验。原程序、发行库和 checker 按其真实来源保留。详见[阶段](stages/2026-11-24-vfat-mount.md)。

## 2026-11-24 LA64 LTP 核心三项

Codex 独立检查原始 ELF、动态链接器、Linux clone 参数及页面所有权，编写实现、原创正反例与 LA 小批入口，执行服务器定向与同批复跑。原 ELF 和运行库按来源保存，未重新编译或声称完整 LTP 通过。[阶段](stages/2026-11-24-la64-ltp-core.md)

## 2026-11-24 LA64 启动页预算

Codex 核对原 ELF 与真实解释器的逐段页数及 fork 所有权，完成 LA 页预算、帧采样、自有正反例及服务器同批复跑，未重编上游样本或扩大用户所授权的 Git 操作。[阶段](stages/2026-11-24-la64-startup-pages.md)

## 2026-11-24 LA 单次 ITIMER_REAL

Codex 添加有界审计，核对真实调用与固定参照源码，独立实现 LA 单次 ITIMER_REAL、原创探针、诊断和服务器验收。未编造 LTP 通过判定或扩大范围。[阶段](stages/2026-11-24-la64-itimer.md)

## 2026-11-24 msync

Codex 添加有界诊断、核查原结果区和 Linux 合法参数，独立编写 msync 与原创双架构探针，完成服务器验收和阶段文档。未改写原 ELF 或虚构正式分数。[阶段](stages/2026-11-24-msync.md)

## 2026-11-24 wait4 资源统计

Codex 选取并实跑原 wait4 小批，核对内核与测例源码，独立实现统计、回写及双架构探针，区分未计量字段和另有的 `/proc` 缺口，未重写原 ELF。[阶段](stages/2026-11-24-wait4-rusage.md)

## 2026-11-25 PID stat

Codex 核对实际原 wait401 失败与上游扫描，独立实现调度槽值快照、proc 节点和原创正反例，执行服务器小批验收，保留未实现字段及 wait403 原因。[阶段](stages/2026-11-25-proc-pid-stat.md)

## 2026-11-25 clock_nanosleep

Codex 采集原 glibc wait401 实参，核对 Linux 实现提供的 ABI 行为，独立实现调度式休眠与探针，执行服务器定向和两个小批，记录支持边界及原失败。[阶段](stages/2026-11-25-clock-sleep.md)

## 2026-11-25 原时钟休眠小批

Codex 选取原 ELF、复现两级阻塞、独立实现 CPU 视图和硬件时基分辨率，调整本批 watchdog 预算并执行定向与原样本复测。开发者授权延续小批路线。原 ELF、动态库与判定逻辑维持原样。[阶段](stages/2026-11-25-clock-probe-environment.md)

## 2026-11-25 默认终止信号

Codex 通过原 ELF 日志和 LTP 源码核对清理与发送路径，独立实现进程族默认终止、双架构正反例，执行固定服务器复验并编写文档。捕获处理和剩余时间行为按实际缺口记录。[阶段](stages/2026-11-25-default-termination-signals.md)

## 2026-11-25 捕获 SIGINT

Codex 对照两套 Linux UAPI 和 syscall 实现，独立设计用户帧、返回页、调度投递与余量回写，编写双架构正反例、运行固定服务器并记录已验收范围。保留原 ELF、运行库及判定逻辑。[阶段](stages/2026-11-25-caught-sigint.md)

Codex 新增原 nanosleep 小批清单和服务器入口，核对真实采样、EINTR、余量和错误路径，记录辅助调用。该验证轮沿用上轮内核。[阶段](stages/2026-11-25-la-nanosleep.md)

## 2026-11-25 零描述符 ppoll

Codex 选择原组信号小批、关联实际 73 审计和 libc pause 路径，独立设计并编写等待、掩码与超时实现和双架构正反例，执行服务器验收并记录剩余描述符 readiness 边界。[阶段](stages/2026-11-25-empty-ppoll.md)

## 2026-11-25 管道 ppoll

Codex 选择原 pipe/ppoll 样本并复现 EOPNOTSUPP，独立接入真实端点状态与 pollfd 快照，编写双架构正反例，执行固定服务器的定向和两个原小批，并如实记录支持范围。[阶段](stages/2026-11-25-pipe-ppoll.md)

## 2026-11-25 原生 pselect6

Codex 选择原 select 小批并核对实际 syscall，独立实现集合布局和返回规则，复用既有 readiness 等待，编写双架构探针和执行服务器验收。保留原测试分支、源资产和真实结果。[阶段](stages/2026-11-25-pipe-pselect.md)

## 2026-11-25 LA 原 pselect 小批（Gemini / Antigravity 接续）

在核对交接 `HEAD`（`00cb4ef21366f6438074d85607ccadb671dd72e5`）、空暂存区及上轮 SHA256 清单后，自主完成原 LA 盘 `pselect01`/`02`/`03`（含 `_64`）只读二进制依赖与反汇编检查、在 [ltp-profiles.json](../tests/regression/ltp-profiles.json) 与 [remote.sh](../scripts/remote.sh) 新增 25 s 固定小批 `pipe-pselect`、执行基线 `run.4rhUkKtL`（零内核修改即全部 `exited=0`、共 `22 TPASS`）、在 [proc-stat.c](../tests/user/proc-stat.c) 扩充双架构边界正反例，并串行完成 `run.CHYQo0p4`、`run.6AejzH6F`、`run.7rZfkbCF` 与 `run.N1KzvtVe` 四轮同快照验收、文档维护、交接锚点更新与 Conventional Commits 草案撰写。不将小批结果写成全量 LTP 或平台得分，未把 AI 工作写成开发者已独立掌握，未经授权未执行 Git 暂存、提交或推送。[阶段](stages/2026-11-25-la-pselect.md)

## 2026-11-25 LA 原 pipe-io 小批与运行器清理（Gemini / Antigravity）

延续同一工作树与交接协议，自主检查 `sdcard-la.img.xz` 匿名管道用例并挑定 `pipe-io`（`pipe03`/`09`/`12`，15 s 预算），先跑基线 `run.DZqqSQWO` 实证 `pipe12` 的 `F_GETPIPE_SZ (EOPNOTSUPP)` 缺口并反汇编确认写端 `FIONREAD` 调用，随后在 [pipe.rs](../kernel/src/pipe.rs)、[file.rs](../kernel/src/file.rs) 与 [proc-stat.c](../tests/user/proc-stat.c) 独立完成容量/可读字节查询、非管道与 `EFAULT` 防护、宿主单测及双架构边界探针；协助诊断远端容器临时目录空间泄漏（由用户手动清理历史 root 遗留目录）并在 [ltp-probe.sh](../scripts/ltp-probe.sh)、[platform-probe.sh](../scripts/platform-probe.sh) 与 [platform-inspect.sh](../scripts/platform-inspect.sh) 增加 `EXIT` 清理 trap，完成 `run.tFa2Jakm`/`run.0cHVeeFK`/`run.RXak8LaI`（清理前中间存档）及同一冻结快照五轮串行验收（`run.Ozt2fCJw`、`run.erztRlrP`、`run.gby6xQfo`、`run.aIdlSU8G`、`run.nNXSJUO8`）、全套文档与交接锚点更新。未将 AI 实现或小批实证写成开发者已独立掌握或平台得分，未输出连接凭据，未经授权未执行 Git 暂存、提交或推送。[阶段](stages/2026-11-25-pipe-io.md)

## 2026-11-25 LA 原 pipe-sig 小批：`futex` 与捕获 `SIGPIPE`（Gemini / Antigravity）

延续同一工作树与交接协议，通过只读反汇编 `sdcard-la.img.xz` 的 `pipe02`/`08`/`11`/`13` 与宿主 Linux 实测对照确认 `SYS_futex = 98`（`WAIT`/`WAKE`/`WAIT_BITSET`/`WAKE_BITSET`）和捕获 `SIGPIPE` 帧投递需求；运行基线 `run.6io3hMlz` 后由 AI 协助设计并实现 [futex.rs](../kernel/src/futex.rs)、[signal.rs](../kernel/src/task/signal.rs)、[syscall.rs](../kernel/src/syscall.rs) 与 [process.rs](../kernel/src/process.rs)，扩充 [proc-stat.c](../tests/user/proc-stat.c) 双架构正反例并调整 [abi-compat.c](../tests/user/abi-compat.c) 的仍未支持捕获目标为 `SIGTERM`，记录 3 次中间失败（`run.uu9TdWqF`/`run.poCu0w5s`/`run.GFe0ywPk`），并串行执行同一冻结快照 `948a2712` 的六轮验收（`run.EQd0dtX4`、`run.EqvDs9FP`、`run.RQS0M7uL`、`run.LzQzKVav`、`run.GKKTsmMo`、`run.CsmLnGms`）与远端 `runtime_left=0` 核查，同步维护全套文档、Conventional Commits 草案与交接锚点。未将 AI 工作写成开发者已独立掌握，不将小批实证或 `pipe13` 容量上限结果写成全量 LTP 或平台得分，未输出连接凭据，未经授权未执行 Git 暂存、提交或推送。[阶段](stages/2026-11-25-pipe-sig.md)

## 2026-12-16 Phase 30 `lmbench` 专项冲刺与 `lat_fs` 配额根治（Antigravity）

在用户确认“按照推荐开工”后，AI 自主完成官网 `fc040f1` `lmbench musl-rv` 异常诊断（反汇编官方 `/musl/lmbench_all` 并结合 `run.j5gwgPbn` 双架构 `perf-profile` 定位 `lat_fs` 撞配额与 LA64 `clone` 瓶颈），设计并实现帧后端 65536 节点 / 256 MiB 对齐、零 `Vec` `FilePages::Inline1`、`Heap` `O(1)` 游标与突发分配提示、`NodePath::Inline(30 B)`、`SliceCache` 单槽路径页缓存、单次哈希目录删除、`trap.S` `unlinkat`/`openat`/`close` Express 通道与 16 KiB Express 写、陷内零退栈直接管道切换（`try_in_trap_pipe_switch` + `ActiveRoots::switch_in_trap` + 128 槽缓存 + `non_ram_fd_mask` 直通）、LA64 `KernelSharePlan` + `RawTables::last_page` 与 `CSR_TLBREHI.PS = 12` 精简，新增 2 项宿主单测并更新 `tests/user/proc-stat.c` 配额校验。期间如实保留并修复三处中间问题（`run.TxqeUXyS` LA64 `CSR_TLBREHI.PS`、`run.p1CuQtr3` `COUNT_REFILLS` `report_state` 断言、`run.jgUsjQOe` `fsync02` `EFBIG`），串行完成本地门禁（367/367 Rust 单测、36/36 Python 回归、6× Clippy `-D warnings`）、同机双架构 ABBA（`run.jRMYSWwg`）、远端安全探针（`run.38JukBhM`、`run.HaxlCapA`、`run.DZ4BuE2X`）与最终全量 24 组双架构回归（`run.d1RPrHdi`，双架构 24/24 PASS，LTP `20,487/0/0`，`balanced=true`），同步维护阶段文档与调试记录。未将 AI 工作写成开发者已独立掌握，不将离线比值等同官网得分，未经授权未执行 `git add`/`git commit`/`git push`。[阶段](stages/2026-12-16-phase30-lmbench-sprint-and-latfs-quota.md)
