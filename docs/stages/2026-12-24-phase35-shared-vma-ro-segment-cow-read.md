# Phase 35：`SharedFileVma`、`RoVma`/`RoSegment` 只读共享段、零拷贝 COW `read()` 与 `futex`/目录/TLB 深度优化（2026-12-24）

## 1. 背景、问题与目标

在推送 Phase 34（`f1f10d1`）并完成官网 Run 17 实测后，官网总分由 Run 16 的 `2758.3711` 大幅跃升至 **`2777.6181`（`+19.25` 分）**：五项功能保持 **`2094/2094` 全满分**（`ltp 20487`、`libctest 217×2`），`libcbench` 飙升 `+10.11` 至 `146.33`（距榜首 `3.81`），`cyclictest` 飙升 `+8.12` 至 `31.67`（LA64 `musl-la 7.94`、`glibc-rv 7.9925` 反超榜首，距榜首仅 `0.28`），`iozone` 升至 `158.04`（`+0.98`，距榜首 `1.28`），`iperf` `47.57`（距榜首 `0.16`）、`netperf` `39.50`（距榜首 `0.19`）。然而 **`lmbench` 仍为 `260.51`（距榜首 `275.39` 达 `14.88` 分，占距榜首 `20.61` 总差额的 `72%`）**。

本阶段在严格遵守 **1:1 真实硬件时钟、不修改官方只读盘二进制、不抄袭外部代码**的前提下，基于官方实测确认的 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`（`500 MIPS` 确定性时钟）与双架构 `perf-profile` 剖析，集中攻克 `lmbench` 38 项全量瓶颈与 `libcbench` 多线程开销：

1. **`lat_mmap 512k`（`133–158 µs`）与 `bw_mmap_rd_open2close`（`1226–1282 MB/s`）**：此前 `MAP_SHARED` 文件映射逐页在 `PageChunks` 中构造 128 份 `UserPage`（含 128 次 `Rc` 克隆与 128 次逐页写/清零 PTE），`mmap`/`munmap` 每次均付出重元数据搬运代价。
2. **`fork_exit` / `fork_execve` / `fork_sh`（`191–912 µs` / `1608–5710 µs`）**：只读 ELF `PT_LOAD` 段（如 `busybox`/`lmbench_all` 355 页代码段）仍在 `PageChunks` 中按 4 KiB 逐页存储与 `fork` 逐页复制 `Rc`。
3. **`bw_file_rd io_only` / `open2close`（`912–924 MB/s`）**：64 KiB 整页对齐常规文件 `read()` 每次执行 64 KiB 内存拷贝，无法复用已在 RAMFS 帧中的页数据。
4. **`libcbench` 多线程 `futex` 与 `CLONE_THREAD` 开销**：每次无等待者的 `FUTEX_WAKE` 落入 `run_family` 慢路径；`set_robust_list(99)` 未走 Express 通道；`try_fast_mprotect` 上限偏小；轻载 `CLONE_THREAD` 未走直接恢复。
5. **`lat_fs` 路径分配/`mkdirat`/`rmdir` 与 LA64 `lat_ctx` TLB 重填**：`lat_fs` 频繁 `mkdirat`/`unlinkat(AT_REMOVEDIR)` 与 `> 30 B` 路径仍退回慢路径或堆分配；LA64 `paging.S` 地址偏移仍用 2 条指令 `slli.d + add.d`。
6. **基准解析器覆盖补全**：`scripts/perf-score.py` 扩展解析全部 **38/38** 项 `lmbench` 子测（补齐 `lat_mmap_512k`、`bw_file_rd_*`、`bw_mmap_rd_*`、`lat_fs_*`、`lat_ctx_*` 等），确保本地 `-icount shift=1` A/B 不遗漏任何官网计分子项。

本阶段全部改动保留在 `HEAD = f1f10d1` 之上的**未提交工作树**中，未执行 `git add` / `git commit` / `git push`。

## 2. 核心设计、关键不变量与双架构实现

- **源码快照哈希**：`git diff -- kernel/src | sha256sum` = `2b3880211c683363292eaf56b594e144daec0efae35f436ee7b6f1b6702410f0`（20 文件变更，`+3655 / -206` 行）。
- **探针后洁净 `make all` 产物**：
  - `kernel-rv`：`c7d7ff8aa98159056ff2281cbe61ddb87f44c49d01e092573aa9eac09771857f`
  - `kernel-la`：`1dcf64be4bc0acc748bc615b51d9e3a3c2de2e50e34aaaad83724d0bfb9a2419`

### 2.1 Wave 1A + 1A-fix：`SharedFileVma` 紧凑共享映射与紧致原始 L0 PTE 急映射

- **入口文件**：[kernel/src/mm/paging.rs](../../kernel/src/mm/paging.rs)、[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)、[kernel/src/mm/user_store.rs](../../kernel/src/mm/user_store.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)。
- **机制与不变量**：
  1. `SharedFileVma`（装入惰性 `Box<AuxVmas>`，避免扩大 `UserAddressSpace` 根堆占用）以单条 VMA 记录整段 `MAP_SHARED` RAMFS 映射的 `Rc<SharedMapping>` 与页范围，替代逐页插入 128 项 `UserPage`。
  2. 映射时经 `PageTables::map_phys_addrs_l0` 以紧致原始 `*mut u64` L0 页表写入一次性急映射所有物理帧（`mprotect`/部分 `munmap`/跨 VMA 分裂按需物化降级）；`munmap` 时成段 `fast_zero_bytes` 清零 L0 槽位并做范围 TLB 刷新，不再逐页拆解 `PageChunks`。
  3. 同步更新 `is_shared_file_page`（覆盖 `SharedFileVma`），确保 `resolve_private_*`/`try_with_private_*` 等私有页快路径严守共享映射隔离边界。

### 2.2 Wave 1B：`RoSegment` + `RoVma` 只读共享段（`Ext4PageCache` LRU + 紧致 L0 急映射）

- **入口文件**：[kernel/src/mm/ext4_cache.rs](../../kernel/src/mm/ext4_cache.rs)（+1 宿主单测）、[kernel/src/mm/user_store.rs](../../kernel/src/mm/user_store.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)（+1 宿主单测）、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/user_elf.rs](../../kernel/src/user_elf.rs)。
- **机制与不变量**：
  1. `Ext4PageCache` 内置 8 槽 LRU `RoSegment` 缓存（`get_or_build_ro_segment`），将只读 ELF `PT_LOAD` 段（如 `busybox`/`lmbench_all` 文本段）聚合为单份 `Rc<RoSegment>`（含连续物理地址数组与底层缓存页租约）。
  2. `UserAddressSpace` 通过 `AuxVmas.ro`（`RoVmas`）以 `O(1)` 元数据挂载整段 `RoVma`：`execve` 与 `fork` 均仅做 1 次 `Rc::clone` + `map_phys_addrs_l0` 紧致 L0 PTE 批量填充；遇 `mprotect(PROT_WRITE)`、部分 `munmap` 或写故障时精确物化受影响页并自动回退为标准 `UserFrame::Cow`，完整保留写入隔离与物理帧回收平衡。

### 2.3 Wave 1C：64 位 `futex_waiter_bloom`、`set_robust_list` Express、`mprotect` 扩展与轻载 `CLONE_THREAD` 快恢复

- **入口文件**：[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)。
- **机制与不变量**：
  1. 64 位精确超集布隆过滤 `futex_waiter_bloom`（私有用 `1 << (((addr >> 2) ^ (addr >> 8)) & 63)`，共享置 `u64::MAX`）从 `Family` 同步至 `FastFileCtx`/`ExpressAsmCtx`，由双架构 `trap.S` `.Ltry_futex_guard` 直接判定：位为 0 时确定无等待者，`FUTEX_WAKE` 纯汇编/陷内秒返 `0`；唤醒、超时与 `FUTEX_REQUEUE` 同步维护并在慢扫描时对账。
  2. Express 通道新增 `set_robust_list(99)` 陷内处理；`try_fast_mprotect` 上限放宽至 `<= 256 KiB` 覆盖线程栈保护页。
  3. 轻载 `CLONE_THREAD`（`rt_len == 0 && !any_timers && !any_waiters && ready_snapshot <= 2`）支持 `fast_resume = Some(index)`，并在 `1 -> 2` 跃迁时于 `#[cfg(feature = "disk-suite")]` 下显式武装 `active_slice_deadline` + `watchdog::publish_alarm` 保障纯 CPU 自旋可抢占，同时引入 `keep_identity_on_self_resume` 保障 `SYS_FUTEX`/`CLONE_THREAD` 自恢复期间 `current::identity()` 始终有效。

### 2.4 Wave 2A：零拷贝 COW `read()`（`FilePageBacking::Cow` + Move-Only 紧致 L0 安装）

- **入口文件**：[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)（+1 宿主单测）、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)。
- **机制与不变量**：
  1. `ramfs` 新增 `FilePageBacking::Cow(Rc<OwnedFrame>)` 与 `has_cow_pages` 标志。所有写入、截断、打洞、`shared_pages`/`shared_mapping` 共享映射路径均先调用 `break_cow_page`/`break_cow_range` 断链为独立可写页；`express_meta` 在 `has_cow_pages` 为真时清除快速直写标志，杜绝绕过 COW 断链。
  2. `express_read_cross_multi` 仅在 `(16384..=65536).contains(&avail)` 且文件偏移与用户缓冲均页对齐时，经 `RawFileNode::try_borrow_cow_pages` + 仅移动语义的 `UserAddressSpace::try_install_cow_slice`（紧致 L0 写只读 PTE，配合 `MAX_TARGETED_VA_FLUSH = 64 KiB` 精准范围刷新）零拷贝安装 COW 页。对 `iozone -r 1k`（`<= 4 KiB`）零触发、零开销，精准覆盖 `lmbench bw_file_rd`（`valloc(65536)`）。
  3. 不同于 Phase 29 已证伪的旧版（逐页 `remap_page` + 整 ASID `flush_asid`），本实现采用紧致 L0 批写 + `<= 64 KiB` 精准 VA 刷新，单核 `-icount` 下稳定正收益 `+52%～+58%`。

### 2.5 Wave 2B & 2C：`NodePath::Joined`、Express `mkdirat`/`rmdir` 与 LA64 `alsl.d`

- **入口文件**：[kernel/src/fs/vfs.rs](../../kernel/src/fs/vfs.rs)、[kernel/src/fs/overlay.rs](../../kernel/src/fs/overlay.rs)、[kernel/src/fs/procfs.rs](../../kernel/src/fs/procfs.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/loongarch64/paging.S](../../kernel/src/arch/loongarch64/paging.S)。
- **机制与不变量**：
  1. 新增 `NodePath::Joined`（维持 `size_of::<NodePath>() <= 32`，`OpenFiles` 堆占用零增长）并令 `SliceParentDir.shared_path` 按需惰性分配（仅 `openat` 且 `path.len() > 30 && name.len() <= 15` 时触发）；扩展 `ram_dir_mkdir`/`ram_dir_rmdir` 并接入 Express `mkdirat(34)`（`EXPRESS_NON_IO_LUT[34] = 1`）与 `unlinkat(AT_REMOVEDIR)`。
  2. LA64 `paging.S` 以 4 条单指令 `alsl.d` 替换 `slli.d + add.d` 缩短 TLB 重填关键路径，双架构仅 LA64 受益（`lat_ctx_32k_16p..96p` 降低 `-0.15～-0.18 µs`、`+5.7%～+6.6%`）。

### 2.6 工具链与回归脚本

- [scripts/perf-score.py](../../scripts/perf-score.py) 与 [tests/regression/test_perf_score.py](../../tests/regression/test_perf_score.py)：补全 38/38 `lmbench` 指标解析，**36/36** Python 回归单测通过。

## 3. 中途排错与修正记录

1. **`w1ac` 初版 `SharedFileVma` 惰性映射致 `pagefault` 退化**：初版 `SharedFileVma` 采用按需缺页触发导致 `lat_pagefault` 额外陷入并退化；改为 `map_phys_addrs_l0` 紧致 L0 急映射后，`pagefault` 恢复至 `0.0117–0.0122 µs`（RV64）/ `0.0567–0.0574 µs`（LA64），同时 `lat_mmap_512k` 降至 `11–13 µs`（10–14×）。
2. **`b_malloc_thread_*` 在 `musl` 下的 `futex` 布隆唤醒修正**：初版全局 `futex_waiter_count > 0` 一刀切退慢路径令 `musl` 多线程分配器无等待键也无法命中快路径；改为 64 位精确地址哈希布隆过滤 `futex_waiter_bloom` 后恢复并提速（`b_malloc_thread_local` `musl-la +8.3%`、`musl-rv +4.9%`）。
3. **`w2` 初版 `SliceParentDir.shared_path` 无条件 `Rc<Vec<u8>>` 分配拖慢 `lat_fs_*_delete`**：改为仅在 `openat` 且 `path.len() > 30 && name.len() <= 15` 惰性分配后，恢复 `lat_fs_0k_delete` 至 `183k–188k`（glibc）/ `166k–174k`（musl）。
4. **Wave 1B 编辑残留与边界修正**：修复 `user_elf.rs` 重复替换块与 `user.rs` `is_shared_file_page` 漏覆 `SharedFileVma` 问题；单测补齐 `ext4_cache` 纯 `.bss` 尾页 `valid > 0` 守卫。
5. **本地 `scripts/pthread-probe.sh` RV64 超时根因与双缺陷修复**：`pthread_clone.c` 末尾纯 CPU 自旋抢占测试（`while (preempt_ticks == 0) {}`）触发 5 s 看门狗超时。根因定位为 Wave 1C 在 `UserEvent::Fork { CLONE_THREAD }` 将 `ready_snapshot` 由 `1` 增至 `2` 并直接走 `fast_resume = Some(index)` 时，绕过了慢调度循环的 `active_slice_deadline` / `watchdog::publish_alarm` 武装导致无抢占定时器触发；同时顺带暴露 `SYS_FUTEX` 与 `CLONE_THREAD` 自恢复路径在 `match event` 前提前 `user_identity_clear()` 致续跑切片 `current::identity()` 为 `None` 的潜伏缺陷。补齐 `1 -> 2` 抢占闹钟武装与 `keep_identity_on_self_resume` 守卫后，`scripts/pthread-probe.sh riscv64` 4 秒通过且 `final7` `-icount shift=1` 复测 `0.0%` 性能回退（`100.10` vs `final6`）。

## 4. 实际验证证据（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）

### 4.1 静态门禁、单测、安全探针与洁净构建

- `cargo +nightly-2025-05-20 fmt --all --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**378/378 PASS**（0 告警，新增 `ext4_cache_builds_reuses_and_releases_ro_segments`、`ro_vma_eager_map_fork_mprotect_cow_unmap_and_cow_slice_preserve_frames`、`cow_borrow_read_isolates_writes_and_shared_mappings_and_balances_frames` 3 项宿主单测）。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- 6 组 Clippy `-D warnings`（`riscv64imac-unknown-none-elf` / `loongarch64-unknown-none-softfloat` × `default` / `contest` / `disk-suite`）：**6/6 PASS**，0 告警。
- 本地安全与子系统探针：
  - `abi-probe.sh`（最终 `process.rs` 修复后复测）：PASS，根堆峰值 **`1,398,016 B < 1,400,000 B`**，`heap`/`frames balanced=true`。
  - `pthread-probe.sh riscv64`（修复后复测）：**PASS**（`clone`/`clone3` `CLONE_THREAD`、TLS、`clear_tid`、`tgkill`、线程内 `fork`、纯 CPU 抢占与 `exit_group`）。
  - `pipe-probe.sh riscv64`、`vm-probe.sh`、`shared-probe.sh`、`exec-probe.sh`、`readv-probe.sh`、`nofile-probe.sh`、`thread-probe.sh`，以及 `msync-probe`/`fd-probe`/`proc-stat-probe`/`wait-rusage-probe`/`positioned-vector-probe` 的 RV64 段全通过（本地 WSL 无 `loongarch64-linux-gnu-gcc`，LA64 由官方只读盘 24 组回归覆盖）。
- 探针后洁净 `make all`：`kernel-rv` = `c7d7ff8aa981...`、`kernel-la` = `1dcf64be4bc0...`（与 24 组回归镜像逐字节一致）。

### 4.2 双架构确定性 `-icount shift=1` 同条件性能 A/B（vs 基线 `f1f10d1`）

统一命令（与官网 Run 17 实测参数一致）：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，只读原盘（`readonly=on`），`rc = 0`，双架构 `heap`/`frames balanced=true`、0 PANIC/TRAP：

- **最终修复后 `final7` vs `base-f1f10d1`（`lmbench,libcbench`）**：
  - **Weighted Perf Index**：**`111.50 (+11.50%)`**（`58` 项提速 `>= +5%`，`28` 项提速 `>= +30%`）
  - **`lmbench`（38/38 项完整统计）**：**`1.183x (+18.3%)`**（`glibc-la +15.5%`、`glibc-rv +19.1%`、`musl-la +18.5%`、`musl-rv +20.0%`）
  - **`libcbench`**：**`1.012x (+1.2%)`**（`glibc-la +1.4%`、`glibc-rv +0.9%`、`musl-la +1.4%`、`musl-rv +1.2%`；较 `final6` 严格 `1.000x` 无回退）
- **核心单项跃升（`base-f1f10d1 -> final7`）**：
  - `lat_mmap_512k`：`134→12 µs (+1016.7%)`（glibc-la）、`158→12 µs (+1216.7%)`（glibc-rv）、`133→13 µs (+923.1%)`（musl-la）、`158→11 µs (+1336.4%)`（musl-rv）
  - `bw_mmap_rd_open2close`：`1274.5→1809.5 MB/s (+42.0%)`、`1225.6→1855.7 MB/s (+51.4%)`、`1282.1→1803.6 MB/s (+40.7%)`、`1227.0→1855.7 MB/s (+51.2%)`
  - `bw_file_rd_io_only`：`924.2→1409.6 MB/s (+52.5%)`、`923.4→1461.9 MB/s (+58.3%)`、`922.4→1426.3 MB/s (+54.6%)`、`924.2→1462.2 MB/s (+58.2%)`
  - `bw_file_rd_open2close`：`911.7→1385.5 MB/s (+52.0%)`、`912.4→1422.6 MB/s (+55.9%)`、`911.2→1387.7 MB/s (+52.3%)`、`912.0→1417.8 MB/s (+55.5%)`
  - `fork_exit`：`912.3→738.9 µs (+23.5%)`、`278.4→160.6 µs (+73.3%)`、`216.2→133.9 µs (+61.5%)`、`191.1→118.1 µs (+61.7%)`
  - `fork_execve`：`969.5→783.0 µs (+23.8%)`、`334.1→203.0 µs (+64.6%)`、`255.2→173.1 µs (+47.5%)`、`228.3→155.7 µs (+46.6%)`
  - `fork_sh`：`5710→3739 µs (+52.7%)`、`3148→1959 µs (+60.6%)`、`1608→962 µs (+67.1%)`、`2155→1352 µs (+59.5%)`
  - `lat_ctx_32k_16p..96p`（LA64 `alsl.d`）：`glibc-la 2.69/2.89/2.96/2.98 → 2.53/2.71/2.78/2.80 µs (+6.3%～+6.6%)`，`musl-la 2.78/2.98/3.05/3.07 → 2.63/2.81/2.88/2.89 µs (+5.7%～+6.2%)`
  - `lat_fs_*`：`musl-la 0k/1k/4k/10k create +7.5%～+13.4%`，`musl-rv 0k/1k create +9.3%～+12.5%`、`1k delete +26.2%`
  - `libcbench`：`total_time` 四列全降（`2.510→2.499` / `2.733→2.713` / `3.928→3.911` / `4.523→4.482 s`），`b_pthread_createjoin_serial1` `musl-rv +35.8%` / `musl-la +30.4%`，`serial2` `glibc +14.5%～+16.8%`，`b_malloc_thread_local` `musl +4.9%～+8.3%`。
- **全 6 套件护栏（`final6`，`690.7 s`，`-icount shift=1`，`heap`/`frames balanced=true`）**：
  - `iozone`：零回退（`auto_rewrite 959–1,053 MB/s`、`t4_readers 1,187–1,345 MB/s`、`t4_rewriters 1,168–1,288 MB/s`）
  - `iperf`：零回退（`basic_tcp 48.2–48.3 Gbps`、`parallel_tcp 67.1–69.7 Gbps`、`basic_udp 19.0–19.8 Gbps`、`parallel_udp 22.9–23.5 Gbps`）
  - `netperf`：零回退（`tcp_rr 91.6–96.6k trans/s`、`udp_rr 74.2–80.3k trans/s`、`tcp_stream 1,900–1,968 Mbps`）
  - `cyclictest`：四列全 4 阶段 `'success'` + `kill hackbench: success`，`stress_p8_active_threads = 8/8 × 4`、`stress_p8_avg = 2.38–3.00 µs`、`stress_p1_max = 2.0 µs`（glibc-la/glibc-rv/musl-la）/ `56.0 µs`（musl-rv）。

### 4.3 双架构完整 24 组官方只读原盘回归（`scripts/check-default-entry.py` 严格验收）

统一命令：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`（`shift=3` 在单指令超时压力上比官网 `shift=1` 严格 4×，同时将整盘本地复核耗时控制在 13.4 分钟），洁净 `make all` 产物，只读原盘（`readonly=on`），并行耗时 **`801.0 s`**（较 Phase 34 `911.1 s` 缩短 `110 s`，`rc_rv = 0`, `rc_la = 0`），**0 PANIC、0 TRAP**，只读双盘前后 SHA-256 严格一致（RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`、LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`）：

- **`scripts/check-default-entry.py --arch riscv64`**：**`DEFAULT ENTRY PASS (riscv64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,064 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,142 passed / 0 failed / 0 broken`
  - `libctest-musl`：**`217/217`**（`107 + 110`，`unsupported = 0`）；`libctest-glibc`：`177/217`（`88 + 89`，`unsupported = 0`）
  - `cyclictest-musl` & `cyclictest-glibc`：全 4 阶段 `'success'`、`kill_hackbench: 'success'`
  - 资源回收：`heap free = 33542752 -> 33542752 balanced=true`，`frames free = 248949 -> 248949 balanced=true`
- **`scripts/check-default-entry.py --arch loongarch64`**：**`DEFAULT ENTRY PASS (loongarch64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,089 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,192 passed / 0 failed / 0 broken`
  - 四列 LTP 合计：**`ltp-musl = 10,153`**、**`ltp-glibc = 10,334`**、总计 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**
  - `libctest-musl`：**`217/217`**（`107 + 110`，`unsupported = 0`）；`libctest-glibc`：**`179/217`**（`89 + 90`，`unsupported = 0`）
  - `cyclictest-musl` & `cyclictest-glibc`：全 4 阶段 `'success'`、`kill_hackbench: 'success'`
  - 资源回收：`heap free = 33542656 -> 33542656 balanced=true`，`frames free = 248865 -> 248865 balanced=true`

## 5. 已知限制与后续冲刺方向（Phase 36 冲击 `2793+` 前十）

1. **离线比值不等同官网得分**：`final7` 的 `lmbench +18.3%` 预计可带来可观官网 `lmbench` 增量，但实际得分与排名以用户审阅、授权拆分提交并推送送测结果为准。
2. **下一阶段（Phase 36）高 ROI 方向**：
   - **`lmbench` 剩余热点**：(a) `glibc-la` `GNU_RELRO` 100 页在 `mprotect(PROT_READ)` 后仍散落 `PageChunks` 致 `fork_exit 739 µs`（可压缩为只读共享 `RoVma`）；(b) `lmdd` 8 KiB 写落出单页 `.Lasm_write`；(c) `Simple fstat`/`stat`/`open/close`/`sig_install`/`sig_overhead`/`select_100_fd`/`pipe_latency` 进一步压低确定性指令数。
   - **`libcbench`（距榜首 `3.81` 分）**：`musl` `b_pthread_createjoin_serial1/2`（`0.11–0.22 s`）、`b_malloc_thread_local/stress`（`0.13–0.17 s`）及 `b_malloc_bubble/sparse`（`0.05–0.09 s`）。
   - **`iozone`（距榜首 `1.28` 分）与 `cyclictest`（距榜首 `0.28` 分）**：排查 `cyclictest musl-rv` `stress_p1_max 56 µs` 毛刺与 `iozone` 剩余写/读路径指令数。
