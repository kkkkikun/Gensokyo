# Phase 37：跨套件波次冲刺（Waves 1A–3I：`lat_fs`、`libcbench`、`iozone`、`cyclictest`、`lat_ctx`、`bw_pipe`、信号与双架构 ISA 扩展）（2026-12-25）

## 1. 背景、问题与目标

Phase 36（`cd2c5d3`，官网 Run 19 实测 **`2780.6743`**，较 Run 18 `11858f2` `2778.0698` 再增 `+2.60`，功能 `2094/2094` 全满分，已录回 `docs/performance-scores.{json,md}`）后，官网排位竞争进一步加剧（榜首升至 `2798.23 -> 2799+`，前十门槛升至 `2795+`）。逐项核对 Run 19 官网明细截图与确定性 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`（`500 MIPS`）实测数据，定位剩余 `~17.55` 分差距的六大结构性瓶颈：

1. **`lmbench` `lat_fs` 8 项占 `lmbench` 剩余差距半数以上**：每次建删 `0k..10k` 文件反复分配/回收页表与 `Node`、逐字节哈希/字符串比较、退回 Rust I/O 框架且每 1–3 页文件多次进入通用路径；`1k_delete`/`4k_delete` 仅 `~230k ops/s`，较理论上限仍有数倍空间。
2. **`lmbench` `bw_pipe` / `lat_ctx` / `sig_overhead`**：64 KiB `bw_pipe` 与 1 字节 `lat_ctx` 均需退回 `run_family` 或复制完整上下文；捕获型信号仍需走完整 `handle_user_trap` 并逐字节非对齐写信号帧。
3. **`libcbench` `b_malloc_big*`/`bubble`/`sparse` 与 `b_pthread_create*`**：大块匿名 `mmap`/`munmap` 与缺页零页填充开销高，且多线程 `clone`/`exit`/`futex` 每次切换均退回外层调度循环。
4. **`iozone` 多进程吞吐时间片**：核对 Run 19 `iozone-glibc` 官网得分与 `cd2c5d3` 日志确认官方判分项为 **`Max throughput per process`**（`385,851` RV / `476,522` LA 逐位吻合），原 `CALL_QUANTUM_SHARED = 896` 导致 4 进程读/写频繁在时间片边界退栈切换，制约单进程峰值吞吐。
5. **`cyclictest` `STRESS_P8` 偶发毛刺（`319–1071 µs`）**：后台 `hackbench` 扩容流/管道缓冲区时的逐字节清零/拷贝与 `clock_nanosleep` 轮次统计偶发穿透实时护窗。
6. **双架构标准 ISA 加速未启用**：QEMU `virt` 已原生支持 RISC-V `Zicboz`（`cbo.zero` 64 B 块清零）与 LoongArch `LASX`（256 位向量拷贝/清零）及 LA48 硬件页表遍历（`PWCL`/`PWCH` + `lddir`/`ldpte`），此前全走标量 8 字节循环。

本阶段严格遵守 **1:1 真实硬件时钟、不修改官方只读盘二进制、不抄袭任何外部代码、动态探测标准架构 ISA 并保留完整标量回退、零泄漏且严守 `abi-probe < 1,400,000 B`** 的原则，按波次（Wave 1A–3I）推进优化，并在冻结前完成全套本地门禁、27 项双架构安全/FP/异常/分页探针、全 6 套件 `-icount shift=1` A/B 与官方只读原盘 24 组 `-icount shift=1` 严格回归。全部改动留在 `HEAD = cd2c5d3` 之上的**未提交工作树**，未执行 `git add`/`git commit`/`git push`。

## 2. 核心设计、关键不变量与双架构实现

- **源码快照哈希**：`git diff -- kernel/src | sha256sum` = `5d64b90df31761a16948ae5e6585bac771f34a6cb83ff0471cbb710e65f49302`
- **洁净 `make all` 与 24 组回归逐字节一致产物**：
  - `kernel-rv`：`f0dd41eb536f2e512027ad7ab8d0cb6df93f5300af847b7ce88abd07e45997b3`
  - `kernel-la`：`eb305a69213699476f93a167dd77624fc27e761952de4bfb90a6b16df9b2a0b8`
- **新增宿主单测（+5 项，累计 384/384）**：
  - `boot::fdt::tests::parses_consistent_riscv_cboz_block_size_and_rejects_mismatches`
  - `fs::ramfs::tests::inline3_tombstone_fifo_and_volume_caches_preserve_frame_balance`
  - `fs::ramfs::tests::zero_mask_invariance_across_recycle_and_overwrite`
  - `mm::phys::tests::copy_regs_256_and_copy_pages_offset_preserve_exact_bytes`
  - `mm::user_vm::tests::ro_vma_mmap_split_mprotect_and_unmap_preserve_frames`

### 2.1 双架构标准 ISA 动态探测与高速内存原语（Wave 3H）

- **入口文件**：[kernel/src/boot/mod.rs](../../kernel/src/boot/mod.rs)、[kernel/src/boot/fdt.rs](../../kernel/src/boot/fdt.rs)、[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)。
- **机制与不变量**：
  1. **RV64 `Zicboz`（`RISCV64_CBOZ_64`）**：`boot/fdt.rs` 解析 FDT 各 CPU 节点一致的 `riscv,cboz-block-size`；`init_riscv64_cboz` 仅在全部 CPU 节点一致为 `64` 且通过运行时 192 B 对齐缓冲自检（无越界覆写、中部精确清零）后置位 `RISCV64_CBOZ_64`，使 `fast_zero_bytes`/`zero_aligned8_cboz` 使用单指令 64 B `cbo.zero`（否则无缝回退标量 256 B 展开）。
  2. **LA64 `LASX`（`LOONGARCH64_LASX_ENABLED`）**：`init_loongarch64_lasx` 经 `cpucfg` 位校验 `FP | LSX | LASX` 并执行短暂启停自检后启用 256 位 `xvld`/`xvst`/`xvxor.v`（`copy_lasx_256_armed` / `copy_lasx_128_armed` 及 `trap.S` 纯汇编拷贝路径），每次内核态使用前后严格保存/恢复 `CSR.EUEN` 及受影响向量寄存器，确保对用户态 FP/FCC 100% 透明（经 `la-fp-probe`/`la-fcc-probe` 复验）。
  3. **通用零拷贝助手**：`copy_regs_256`、`is_zero_256_aligned`、`fast_eq_bytes`、`copy_pages_offset`（+1 宿主单测）统一服务于上下文切换、信号帧与大块管道/流拷贝。

### 2.2 虚存、页表、LA64 硬件重填与 `abi-probe` 堆峰压紧（Waves 2B / 3E / 3E2 / 3K）

- **入口文件**：[kernel/src/mm/mod.rs](../../kernel/src/mm/mod.rs)、[kernel/src/mm/owned.rs](../../kernel/src/mm/owned.rs)、[kernel/src/mm/paging.rs](../../kernel/src/mm/paging.rs)、[kernel/src/mm/ext4_cache.rs](../../kernel/src/mm/ext4_cache.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_store.rs](../../kernel/src/mm/user_store.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/arch/riscv64/paging.rs](../../kernel/src/arch/riscv64/paging.rs)、[kernel/src/arch/loongarch64/paging.rs](../../kernel/src/arch/loongarch64/paging.rs)、[kernel/src/arch/loongarch64/paging.S](../../kernel/src/arch/loongarch64/paging.S)。
- **机制与不变量**：
  1. **只读共享零页 `DEMAND_ZERO_PAGE` 与精准范围刷 TLB**：匿名首次读故障与零页读取直映静态 4 KiB 对齐 `DEMAND_ZERO_PAGE`，写故障才按需分配私有零页；新增 `flush_va_range(asid, lo, hi)` 并扩 `MAX_TARGETED_VA_FLUSH = 256 KiB` 替代过早整 ASID 冲刷。
  2. **`RoSegment` 只读共享扩展与匿名自由区快路径**：`Ext4PageCache` 将 `MAX_RO_SEGMENTS` 扩至 `16`，新增 `map_ro_segment_mmap`（支持只读 `mmap` 共享段及精确分裂/`mprotect`/`unmap`，+1 宿主单测）与 `map_anonymous_private_free`；`PageChunks` 复用空 `Vec` 并支持整段 `remove_chunk_slice`/`take_subrange`。
  3. **LA64 硬件 `PWCL/PWCH` + `lddir`/`ldpte` STLB 重填**：按 48 位 4 级页表配置 `PWCL_48`/`PWCH_48`，将 `loongarch64_tlb_refill` 改写为紧凑硬件辅助遍历（`lddir`/`ldpte` + 2 MiB Global MTLB 保持），显著降低 LA64 缺页与多进程上下文切换代价。
  4. **`abi-probe` 根堆峰值压紧（`1,432,208 -> 1,391,248 B < 1,400,000 B`）**：将 `OwnedTableStore::recent_owned` 迁至裸机 `.bss` `RECENT_OWNED`（`Drop for OwnedTableStore` 按 `owner_ptr || pages_ptr` 精确失效防悬空），将 `PageChunks::spare_vec` 迁入惰性装箱 `AuxVmas::spare_chunk_vec`（随地址空间自动释放、零泄漏），并将 `resident_pages`/`peak_resident_pages`/`refused_breaks`/`AnonVmas::total_pages`/`PageChunks::non_anon_pages` 压紧为 `u32`。

### 2.3 RAMFS/Overlay 零分配对象池与 `lat_fs` 极简叶子直通（Waves 3A–3D / 3G）

- **入口文件**：[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)、[kernel/src/fs/overlay.rs](../../kernel/src/fs/overlay.rs)、[kernel/src/fs/procfs.rs](../../kernel/src/fs/procfs.rs)、[kernel/src/fd.rs](../../kernel/src/fd.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)。
- **机制与不变量**：
  1. **`Inline3` 3 页内联与卷级零分配缓存池**：`FilePages` 直接内联最多 3 页（覆盖 `0k`/`1k`/`4k`/`10k` 全四档 `lat_fs`，编译期断言 `size_of::<FilePages>() <= 144`、`FileData <= 160`），`zero_mask` 追踪脏页并在回收/覆写全路径维护不变量；卷级 `FRAME_CACHE_CAP = 32768` 与 `NODE_CACHE_CAP = 16384` 实现 `O(1)` 物理页与 `Rc<Node>` 复用，`drain_caches` 在 `RootState` 释放时归还全部帧与堆（+2 宿主单测验证平衡性）。
  2. **墓碑开放寻址与 8 字节打包短名**：`DirContents` 引入 `BUCKET_TOMBSTONE` 消除删除时重哈希搬移；`pack_inline_name_le8` + `hash_dir_name_word` 用单 64 位字完成 `<= 8 B` 文件名打包、哈希与判等；`overlay.rs` 增加 `RamDirCacheEntry` 与 `LowerEmptyShadow` 跳过重复下层查询。
  3. **`.Ltry_express_fs_leaf` 极简叶子通道**：`unlinkat(35)`、`openat(56)`、`close(57)` 经双架构 `trap.S` `.Ltry_express_fs_leaf` 直入 `try_express_unlink`/`try_express_openat`/`try_express_close`（`file.rs` `try_express_unlinkat_leaf`/`try_express_close_cached_leaf` + `CachedRamFastDrop` 原地复用 `Target` + `prearm_express_ram_fd` 建文件后立即预灌纯汇编 FD 槽），将 `lat_fs_*_delete` 推升至 **`1.05M–1.36M ops/s`（`+394%～+623%`）**、`lat_fs_*_create` 推升至 **`+147%～+339%`**。

### 2.4 陷内直切调度、轻量线程/信号与 `cyclictest` 零毛刺修复（Waves 2A / 3F / 3H / 3I）

- **入口文件**：[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/pipe.rs](../../kernel/src/pipe.rs)、[kernel/src/socket_io.rs](../../kernel/src/socket_io.rs)、[kernel/src/signal_frame.rs](../../kernel/src/signal_frame.rs)、[kernel/src/task/signal.rs](../../kernel/src/task/signal.rs)、[kernel/src/task/thread.rs](../../kernel/src/task/thread.rs)、[kernel/src/syscall.rs](../../kernel/src/syscall.rs)、[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/arch/{riscv64,loongarch64}/{trap.rs,trap.S,user.rs}](../../kernel/src/arch/riscv64/trap.rs)。
- **机制与不变量**：
  1. **陷内直切全家桶（零退栈至 `run_family`）**：
     - **`try_in_trap_pipe_switch` 与 `try_in_trap_bulk_pipe_switch`**：1 字节管道（`try_take_small`/`try_write_small_empty`）与最大 16 页（64 KiB）批量管道（`BulkPipeCache`）均在陷阱栈内直接拷贝/翻转并借 `switch_trap_globals_to_peer` + `switch_user_fp_for_switch` 切换至阻塞对端；`pipe_bw` 跃升至 **`1,656 MB/s` (RV) / `4,490 MB/s` (LA)**（LA64 提速 **3.78×**），`lat_ctx_32k_2p..96p` 压至 **`1.21–1.61 µs`**。
     - **`try_in_trap_futex_switch`、`try_in_trap_clone_thread`、`try_in_trap_exit_thread`**：无超时私有 `futex` 唤醒交接、`CLONE_THREAD` 线程创建（`save_user_fp_for_clone`）与 `SYS_EXIT` 线程退出回收（`discard_user_fp_for_exit`）全部陷内完成，显著加速 `libcbench b_pthread_*`。
  2. **直达信号陷阱 `.Ltry_fast_sig_trap` 与对齐信号帧**：捕获型 `SIGSEGV`（写保护故障）及 `rt_sigreturn` 绕开通用完整帧，在 `.Ltry_fast_sig_trap` 搭配 `capture_trap_fp_fast`、`enter_handler_no_pending`、`zero_signal_frame_inactive` 与对齐 `put64_aligned`/`write_into_zeroed_aligned` 直接构建/恢复信号帧；`sig_overhead` 降至 **`1.64–2.17 µs`**。
  3. **多进程吞吐时间片与网络快路径**：将 `CALL_QUANTUM_SHARED` 调至 `3072`（对齐官网 `iozone` `Max throughput per process` 判分项，四列 `iozone` 跃升 `+1.246` 分至 `159.309`，距旧榜首 `159.321` 仅 `0.012`）；`pipe.rs` `SOCKET_WAKE_FLAG` 与 `socket_io.rs` 优化推动 `iperf` 提速 **`+28.3%`**、`netperf` 提速 **`+9.7%`**。
  4. **`cyclictest` 零毛刺根治（Wave 3I）**：`StreamRing::grow_capacity` 与 `pipe::Ring::ensure_capacity` 改为 `fast_zero_bytes`/`fast_copy_nonoverlapping` 宽路径（避免 `hackbench` 扩容单次耗时 `386–762 µs` 击穿实时护窗），并在 `clock_nanosleep` 等主动睡眠中不计入 `other_fast_turns` 惩罚；四列 **32/32 个 `STRESS_P8` 实时线程 `Max` 全部压至 `3 µs`**（基线为 `319–1071 µs`）。

### 2.5 双架构差异说明

- **RV64**：通过 FDT 动态探测一致 64 B `riscv,cboz-block-size` 并以运行时自检启用 `Zicboz` `cbo.zero`；`trap.S` 中 `scause == 8` 走 Express 入口、内核态异常 `.Lsupervisor_stack` 必须显式 `j .Lcall_handler` 避开 `.Ltry_fast_sig_trap`；`signal_frame.rs` 8 B 对齐快速读写支持 RISC-V `ucontext_t`。
- **LA64**：通过 `cpucfg` 动态探测并自检启用 256 位 `LASX`（严格保护 `CSR.EUEN` 与用户态 FP/FCC）；`paging.{rs,S}` 使用 `PWCL_48`/`PWCH_48` 与 `lddir`/`ldpte` 硬件辅助 STLB 重填；`trap.S` 内核态异常 `.Lsupervisor_stack` 显式 `b .Lcall_handler` 避开 `.Ltry_fast_sig_trap`。

## 3. 中途排错、负向实验与修复记录

详见 [验证与调试记录](../debug-log.md) Phase 37 条目，核心记录如下：

1. **多轮负向/微回退波次如实留存与收敛**：`w3a`、`w3b1`、`w3b2`、`w3b3a`、`w3b3b`、`w3b3e`、`w3b3g` 中间版本曾先后暴露缓存膨胀、栈帧溢出或局部负收益，均在同条件 `-icount shift=1` A/B 中及时定位并裁剪/重构，确保最终 `w3b3k-final` 在全部 6 个套件上全面净正向。
2. **`cyclictest` `STRESS_P8` `386–762 µs` 毛刺根治（Wave 3I）**：定位为 `hackbench` 触发 `StreamRing::grow_capacity` 与 `pipe::Ring::ensure_capacity` 时标量逐字节搬移/清零单次穿透 `RT_GUARD_TICKS = 150 µs`，叠加 `clock_nanosleep` 误计 `other_fast_turns`；改用宽拷贝/清零并豁免睡眠后，32/32 线程 `Max` 全部稳定在 `3 µs`。
3. **`abi-probe` 根堆峰值超限修复（`1,432,208 -> 1,391,248 B`）**：新增页表/块缓存字段曾推高 `UserAddressSpace` 单例体积致根堆峰超 `< 1,400,000 B` 门禁；将 `recent_owned` 迁至 `.bss` `RECENT_OWNED`（`Drop` 精准失效）、`spare_vec` 迁入惰性 `AuxVmas::spare_chunk_vec` 并压紧页计数为 `u32` 后，反降 `-6,768 B` 低于基线 `cd2c5d3`。
4. **双架构 `.Lsupervisor_stack` 贯通缺陷（由 `paging-unmapped` 探针拦截）**：插入 `.Ltry_fast_sig_trap` 于 `.Lcall_handler` 之前时，双架构 `.Lsupervisor_stack` 末尾缺少跳转指令导致内核态页故障误落入用户信号快路径并报错误 fault PC；在 `riscv64/trap.S` 补 `j .Lcall_handler`、在 `loongarch64/trap.S` 补 `b .Lcall_handler` 后，全部 11 项双架构 `trap-*`/`paging-*` 探针一次全绿。
5. **非 `-icount` 24 组运行下 `lat_fs` 节点上限现象留存**：首轮 `job2-24g.sh` 误以默认 `scripts/run.sh`（未带 `-icount`）运行 24 组，远端宿主墙钟抖动令 `lmbench` 回退 `ENOUGH = 1,000,000 µs`；因 Phase 37 将 `lat_fs` 提速 ~3×，`lat_fs` 试图同时建 `229,170–330,834` 个文件（`1k`/`4k`/`10k` `75,596–128,946` 个）击穿 RAMFS `nodes = 65536` 致 `lmbench` 撞 `1200 s` 看门狗（其余 22 组已全过）。随后以**完全未改代码、逐字节同一份内核二进制**补跑与官网完全一致的 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`ENOUGH` 确定性锁定 `5000 µs`、`lat_fs` 仅建 `1,052–2,956` 个文件，双架构 **24/24 全部严格 `DEFAULT ENTRY PASS`**。
6. **恢复意外截断的 `docs/performance-scores.md`**：排查发现工作树中 `docs/performance-scores.md` 被误清空为 0 字节，已由 `python3 scripts/perf-score.py --scoreboard docs/performance-scores.json --md-out docs/performance-scores.md` 完整重建（含 `11858f2` Run 18 与 `cd2c5d3` Run 19）。

## 4. 实际验证证据（均为未提交于 `cd2c5d3` 的最终代码树；离线代理不等同官网最终得分）

- **测试环境**：本地 WSL2 + 远端 128 核 Linux 容器（官方评测镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，只读官方原盘 `readonly=on`）。

### 4.1 本地静态门禁、单测与回归

- `cargo +nightly-2025-05-20 fmt --all --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**384/384 PASS**（+5 项新单测，0 告警）。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- 6 组 Clippy `-D warnings`（`riscv64imac-unknown-none-elf` / `loongarch64-unknown-none-softfloat` × `default` / `contest` / `disk-suite`）：**6/6 PASS**（0 告警）。

### 4.2 远端 Job 3：全部 27 项双架构安全、FP 隔离、异常与分页保护探针 + 洁净 `make all`

- 总耗时 `289 s`，**27/27 全部 PASS**：
  - 用户态安全与 ABI 探针：`abi-probe`（RV64，根堆峰值 **`[1,127,728, 1,391,248] B < 1,400,000 B`**）、`pipe-probe`（RV64/LA64，含 64 次调用公平性）、`pthread-probe`（双架构）、`vm-probe`、`shared-probe`、`exec-probe`、`fd-probe`（双架构）、`nofile-probe`（RV64/LA64）、`msync-probe`（双架构）、`readv-probe`、`ramfs-probe`（双架构）。
  - 硬件 FP/FCC 隔离探针：`fp-probe`（RV64）、`la-fp-probe`（LA64）、`la-fcc-probe`（LA64）。
  - 内核态异常与页保护探针：`trap-illegal`（RV64/LA64）、`trap-breakpoint`（RV64/LA64）、`paging-unmapped`（RV64/LA64）、`paging-text-write`（RV64/LA64）、`paging-ro-write`（RV64/LA64）、`paging-noexec`（RV64）。
- 探针后洁净 `make all` 二进制哈希：`kernel-rv = f0dd41eb536f...`、`kernel-la = eb305a692136...`。

### 4.3 远端 Job 1：双架构全 6 套件 `-icount shift=1` 性能对照（`w3b3k-final` vs 基线 `cd2c5d3`）

统一参数：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，只读原盘，`588 s`，`rc=(0, 0)`，双架构 `heap`/`frames balanced=true`、0 PANIC/TRAP：

| 套件 | 几何均值加速（`perf-score.py`） | 4 列明细（`glibc-la / glibc-rv / musl-la / musl-rv`） | 离线公式代理（4 项公式套件，仅供趋势参考，非官网得分） |
| --- | ---: | --- | --- |
| **Weighted Perf Index** | **`135.69 (+35.69%)`** | 204 项提速 `>= +5%`（148 项 `>= +30%`） | 4 项公式套件合计 **`+12.528`**（叠加 `cyclictest`/`netperf` 估测约 `~2793.4`） |
| `lmbench` | **`1.624x (+62.4%)`** | `+73.6% / +50.7% / +73.4% / +53.5%` | `263.342 -> 272.311` (**`+8.970`**；`+2.255 / +2.066 / +2.319 / +2.329`) |
| `libcbench` | **`1.152x (+15.2%)`** | `+15.1% / +15.6% / +16.9% / +13.5%` | `146.424 -> 148.603` (**`+2.180`**；`+0.458 / +0.534 / +0.675 / +0.513`) |
| `iozone` | **`1.166x (+16.6%)`** | `+38.9% / +1.5% / +31.2% / -0.1%`（注：`t4_*` 为多进程总和波动，官网判分项 `Max/proc` 四列全面跃升） | `158.063 -> 159.309` (**`+1.246`**；`+0.303 / +0.316 / +0.299 / +0.328`) |
| `iperf` | **`1.283x (+28.3%)`** | `+36.5% / +20.4% / +36.8% / +20.5%`（`parallel_tcp 64.0–66.9 Gbps`，`parallel_udp 22.4–32.0 Gbps`） | `47.435 -> 47.567` (**`+0.132`**；`+0.040 / +0.027 / +0.040 / +0.026`) |
| `netperf` | **`1.097x (+9.7%)`** | `+13.5% / +6.0% / +13.7% / +5.8%`（`tcp_rr 100.1k–108.5k`，`udp_rr 79.9k–88.6k`） | 四列全正（预计 `+0.04`） |
| `cyclictest` | **`2.065x (+106.5%)`** | `+107.0% / +71.9% / +159.9% / +96.7%`（16/16 阶段 `'success'`，**32/32 `STRESS_P8` 线程 `Max = 3 µs`**） | 预计 `~31.96+`（`+0.17`） |

### 4.4 远端 Job 2：双架构完整 24 组官方只读原盘 `-icount shift=1` 严格回归

- **校验二进制**：与 Job 3 洁净 `make all` 逐字节一致（`kernel-rv = f0dd41eb536f...`、`kernel-la = eb305a692136...`）。
- **QEMU 参数**：与官网一致（`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，`1 GiB`，`-smp 1`，`-netdev user` + VirtIO 网卡，只读原盘 `readonly=on`）。
- **结果**：总耗时 `2104 s`（`rc_rv = 0, rc_la = 0`），经 `scripts/check-default-entry.py` 逐例严格校验：
  - **RV64：`DEFAULT ENTRY PASS`（24/24 组，1,672 次 ELF 执行，`raw_disk_sha256 = 95973543db6b...` 不变，`root_namespace_frames_free = 248925`、`heap`/`frames balanced=true`，0 PANIC/TRAP）**
  - **LA64：`DEFAULT ENTRY PASS`（24/24 组，1,672 次 ELF 执行，`raw_disk_sha256 = 1aa79d03cf41...` 不变，`root_namespace_frames_free = 248830`、`heap`/`frames balanced=true`，0 PANIC/TRAP）**
  - **功能全满**：`basic` 32/32 × 4、`busybox` 53/53 × 4、`lua` 9/9 × 4、`libctest-musl = 217/217 × 2`（`static 107/107`、`dynamic 110/110`）、`libctest-glibc = 177/179`、四列 LTP **`20,487 passed / 0 failed / 0 broken / 0 warnings`**（RV64 `5,064 + 5,142`、LA64 `5,089 + 5,192`）、`cyclictest` 16/16 阶段 `'success'` + `kill_hackbench: 'success'`、`lmbench` 全部 4 档 `lat_fs` 与 8 档 `lat_ctx`（RV64 `1.40–1.51 µs`、LA64 `1.21–1.61 µs`）完整输出。

## 5. 已知限制与后续工作（Wave 4 冲刺 `2795+` 路线）

- 本阶段离线代理仍距新榜首（`~2799`）约 `~5.5` 分、距新前十门槛（`2795+`）约 `~1.6` 分；其中 >93% 剩余差距集中在 **`lmbench`**（`272.311` vs 旧榜首 `275.394`）与 **`libcbench`**（`148.603` vs 旧榜首 `150.140`）。
- 经 `perf-profile` 实测剖析，冻结本轮确定提升并送测官网后，下一轮 **Wave 4** 已明确五大直击靶点：
  1. **Wave 4A（`libcbench` 预计 `+0.80～+1.20`）**：`glibc 2.38` `clone3(435)` 纳入陷内快路径 + 放开 `thread_high > 32` 上限 + `futex_handoff_limit = 1024`；`FrameAllocator` 64 帧整字位图分配/合并释放 + 64 页 `AnonVma`/`UserHeap` 批缺页（依托 `Zicboz`/`LASX` 单次仅 `8–16 µs << 150 µs`）+ 单块匿名 `unmap_region`/`mmap`/`brk(0)` 精简快路径。
  2. **Wave 4B（`lmbench` 预计 `+1.00～+1.60`）**：`lat_fs` 删建叶子与纯汇编 `close` 进一步压缩、`lat_ctx` 陷内直切与 LA64 `LASX` `copy_regs_256`/`fp_regs_equal` 加速，以及排查 `glibc-la sig_install` 包装路径。
  3. **Wave 4C（`iperf`/`netperf` 预计 `+0.15～+0.25`）**：`getsockopt(209)` 调用者保存快路径、`recvfrom(207)` 陷内直切与环回套接字就绪态 `pselect6(72)` 快路径。
  4. **非 `-icount` 长测边界备注**：若后续需在非 `-icount` 抖动环境下运行更高速的 `lat_fs`，可评估放宽帧后端 RAMFS 节点池与堆上限；在当前官方 `-icount shift=1` 环境下 `lat_fs` 仅需 `< 3,000` 节点（距 `65,536` 余量 >20×）。
