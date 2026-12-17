# Phase 30：`lmbench` 专项冲刺与 `lat_fs` 配额异常根治（2026-12-16）

## 1. 背景与目标

- **基线版本**：`HEAD = fc040f1`（Phase 29 已推送并完成官网实测，总分 `2662.63`，功能分 `2094/2094` 全满分、`LTP = 10,323 / 10,145`、`cyclictest = 17.92` 创历史新高，见 [performance-scores.md](../performance-scores.md)）。
- **官网暴露的问题与缺口**：
  1. **`lmbench musl-rv` 异常跌至 `28.80`（`-22.93`）**：官网三列健康 `lmbench` 合计上涨 `+11.95`（`glibc-la 56.07`、`glibc-rv 54.80`、`musl-la 56.23`），但 `musl-rv` 在 `fs latency 0k create/remove` 降为 `1.0 / 1.0` 后，其后 `1k..10k`、`bw_pipe`、`bw_file_rd`、`bw_mmap_rd`、`lat_ctx 2..96` 共 18 项全部得 `0.0`（撞 `1200 s` 看门狗）。反汇编官方 `/musl/lmbench_all`（`<measure>`/`<setup_names>`/`<mkfile>`/`<benchmark_rm>`）证实：Phase 29 将 `lat_fs` 提速 `5–7×` 后，宿主抖动触发 `init_timing()` 回退至 `ENOUGH = 1,000,000 µs` 时，`lat_fs` 会将样本数放大至 `25,000–40,000` 个文件，击穿 `RootState` 原有 `limits.nodes = 8192` 与 `data_capacity = 96 MiB`；`<mkfile>` 忽略 `creat() < 0`（`-ENOSPC`）进而触发失败路径回退与 `benchmp` 倍增超时。
  2. **与榜首 `lmbench = 253.81` 的主要差距**：结合双架构 `perf-profile`（`run.j5gwgPbn`）与官方分项明细，剩余最大分差集中在 `lat_ctx 2..32` 与 `Pipe latency`、`lat_fs 0k..10k create/remove`（尤其 `1k`/`4k remove` 仍低于 `255k`/`126k` 官方基线），以及 LoongArch64 `fork+exit`/`fork+execve`（`clone` 比 RV64 慢 `3.5×`）。
- **本阶段目标**：根治 `lat_fs` 配额打爆异常，系统性攻关 `lat_ctx`/`Pipe latency`/`lat_fs`/LA64 `fork` 四条热路径，确保双架构 24 组官方盘全功能、LTP、安全探针与其余 5 大性能套件零回退。

## 2. 设计与关键实现

### 2.1 `lat_fs` 配额扩容与零堆路径/单页文件快路径

- **帧后端 RAMFS 配额扩容与 `statfs` 一致性（[ramfs.rs](../../kernel/src/fs/ramfs.rs)、[overlay.rs](../../kernel/src/fs/overlay.rs)、[proc-stat.c](../../tests/user/proc-stat.c)）**：
  - 仅针对 `PageSource::Frames(..)` 将 `ramfs` 硬上限扩至 `max_nodes = 65536`、`max_bytes = 384 MiB`（`PageSource::Heap` 保持 `(256, 16 MiB)`）。
  - `RootState::new` 设为 `nodes = 65536`、`data_capacity = 256 MiB + 12288`、`file_bytes = 256 MiB`，确保可用 `statfs` 空间（扣除 3 个预置 `/etc/*` 页后 `<= 256 MiB`）与 `file_bytes` 对齐，既容纳 `ENOUGH = 1,000,000 µs` 下的 `lat_fs` 大批量创建，又杜绝 LTP `fsync02` 按 `f_bavail` 写大文件时触发 `EFBIG (27)`。同步更新 `tests/user/proc-stat.c` 中 `test_boot_file_quota` 覆盖单文件 `256 MiB` 与双文件 `2 × 128 MiB` 聚合配额校验。
- **零 `Vec` 单页文件 `FilePages::Inline1`（[ramfs.rs](../../kernel/src/fs/ramfs.rs)）**：
  - 将 `FileData` 的 `(ptrs, backing)` 改为 `enum FilePages { Empty, Inline1 { ptr, backing }, Multi { ptrs, backing } }`（静态断言 `size_of::<FilePages>() <= 56`，零结构膨胀）。`0k`/`1k`/`4k` 文件完全免除 `ptrs`/`backing` 两次堆 `Vec` 分配与释放，且 `express_meta` 直接返回 `&ptr` 作为单元素指针表兼容 `trap.S` 纯汇编快路径，支持 `shared_pages` 就地提升与超过 4 KiB 自动升格 `Multi`。新增宿主单测 `inline_single_page_file_promotes_to_multi_and_supports_express_and_shared`。
- **`Heap` `O(1)` 释放游标与突发分配提示（[heap.rs](../../kernel/src/mm/heap.rs)）**：
  - 新增 `dealloc_cursor: *mut FreeNode`（顺序/簇状释放由 `O(N_holes)` 降至 `O(1)`）与 `alloc_hint_prev`/`alloc_hint_valid`（连续突发分配直取上次拆分尾块，任意 `deallocate` 即清零提示以保持混合负载的严格 first-fit 低碎片）。新增宿主单测 `cursor_and_burst_hint_preserve_coalescing_and_reject_double_free`。
- **零堆深路径、单槽路径页缓存、单次哈希删项与调用者保存 Express 路径（[file.rs](../../kernel/src/file.rs)、[ramfs.rs](../../kernel/src/fs/ramfs.rs)、[process.rs](../../kernel/src/process.rs)、[riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)）**：
  - `NodePath::Inline` 从 `23 B` 扩至 `30 B`（`size_of::<NodePath>() <= 32` 零额外内存），覆盖 `lat_fs` 26–30 B 两级路径。
  - `SliceCache` 增加单槽可读页缓存 `path_page: (u64, usize, usize)`（按 `space.tlb_tag()` 校验），消除 `fast_abs_path`/`fast_at_path` 99.5% 的软件页表遍历；路径缓冲改用 `[MaybeUninit<u8>; 256]` 单趟拷贝并消除 256 B 栈清零；`FastFileCtx` 切片级缓存 `no_specials` 省去每次 `openat`/`unlinkat` 的 2 次 `RefCell` 借用。
  - `DirContents::find_with_slot` + `remove_at_slot` 将每次 `unlink` 的目录哈希查找由 2 次减为 1 次。
  - 双架构 `trap.S` 将 `unlinkat(35)`、`openat(56)`、`close(57)` 接入调用者保存 Express 通道（`express_fs_meta`）；`express_write_cross_multi` 上限由 `8 KiB`（3 段）扩至 `16 KiB`（5 段）以覆盖 `lat_fs 10k`（`10240 B`）。

### 2.2 陷内直接管道切换（`lat_ctx` & `Pipe latency`）

- **零退栈 `try_in_trap_pipe_switch`（[process.rs](../../kernel/src/process.rs)、[user.rs](../../kernel/src/user.rs)、[pipe.rs](../../kernel/src/pipe.rs)、[file.rs](../../kernel/src/file.rs)、[riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)）**：
  - 当单核无活跃/等待 RT 线程（`rt_len == 0 && !any_rt_waiters`）、`!wait_event_dirty`、`ready_snapshot <= 1`、`!is_fresh_entry` 且 `fast_budget > 0` 时，由 `DirectSwitchGuard` 挂接栈上 `DirectSwitchState`。
  - 线程 A 阻塞于空管道 `read(63)` 且存在 `pipe::peek_io_wake_hint()` 指向的阻塞读对端线程 B 时，直接在 `handle_user_trap` 内完成线程 B 的 `fast_pipe_handoff_read`（改用 `raw_description_ptr` 零 `RefCell` 借用）、就地保存线程 A 寄存器、通过 `ActiveRoots::switch_in_trap` 切根/ASID 并覆写活 `TrapFrame` 立即 `RESUME` 线程 B，免除整套 `trap.S` 退栈、`stvec`/`EENTRY` 切换与 `run_family` 调度循环。
  - 切换时为线程 B 预灌 `EXPRESS_ASM_CTX.{user_va_page, user_pa_rw}`（紧随 `write` 零页表遍历）并置 `non_ram_fd_mask = 1 << b_rd_fd`（使下次阻塞 `read` 在 `trap.S` 3 条指令内直接跳过冗余 Express 进栈直达 `try_in_trap_pipe_switch`）。
  - 将 `id_cache` 与 `pipe_read_cache` 由 64 槽扩至 **128 槽**（`& 127`），彻底消除 `lat_ctx 96p` 哈希碰撞；`ActiveRoots` 改用 `Cell` 实现零别名 UB 的 `&self` 陷内切根；复用 `populate_express_fd_cache` 返回 `ExpressFdKind::Pipe(desc_ptr)` 消除管道 `read`/`write` 的二次 FD 查找。

### 2.3 LoongArch64 `fork`/`execve` 与 STLB 重填优化

- **零堆 `KernelSharePlan` 与 `RawTables::last_page`（[mm/paging.rs](../../kernel/src/mm/paging.rs)、[paging.rs](../../kernel/src/paging.rs)、[mm/user.rs](../../kernel/src/mm/user.rs)、[user_elf.rs](../../kernel/src/user_elf.rs)、[process.rs](../../kernel/src/process.rs)）**：
  - `run.j5gwgPbn` 定位 LA64 `clone` 达 `517–576 µs`（RV64 的 `3.5×`）源于 `share_kernel_mappings` 每次 `fork`/`execve` 扫描 `3,584` 项内核页表，叠加 `RawTables::pointer` 的 `O(N)` 线性查找（约 `215,000` 次比较）并重复分配/清零 `PGDH` 根表。
  - 新增零堆内联 `KernelSharePlan`、`PageTables::new_with_shared_high`（`LoongArch48` 直接借用内核 `PGDH` 根页表，保持 `CSR_PGDH` 恒定）与 `RawTables::last_page` `O(1)` 缓存，并在 `map_device`/`map_rtc`/`map_pci_window` 时自动失效计划。
- **LA64 `loongarch64_tlb_refill` 精简（[loongarch64/paging.S](../../kernel/src/arch/loongarch64/paging.S)、[loongarch64/paging.rs](../../kernel/src/arch/loongarch64/paging.rs)）**：
  - `activate()` 启动时一次性将 `CSR_TLBREHI (0x8e)` 置 `PS = 12`（4 KiB），罕见 2 MiB `.Lrefill_block` 填表后立即恢复 `PS = 12`，从而在热路径 `.Lrefill_install_4k` 省去 4 条指令（含 2 次 CSR 读写）。
  - 通过 `COUNT_REFILLS` 汇编常量在 `contest` 特性下关停 `loongarch64_refill_count` 累加（`paging-probe` 非 `contest` 构建保持开启并保留 `count > 0` 断言）。

## 3. 中间缺陷与修正记录

1. **LA64 启动首次 TLB 重填死循环（`run.TxqeUXyS`）**：初版误假设硬件在 TLB 重填异常自动拷贝 `STLBPS` 到 `TLBREHI.PS`，实际 `TLBREHI.PS` 上电复位为 `0` 且 `.Lrefill_block` 会写入 `21`。在 `activate()` 显式初始化 `CSR_TLBREHI = 12` 并在 `.Lrefill_block` `tlbfill` 后立即写回 `12` 后彻底修复。
2. **LA64 `contest` 启动触发 `report_state()` `assert!(count > 0)`（`run.p1CuQtr3`）**：`contest` 特性关停 `loongarch64_refill_count` 累加后 `report_state()` 仍无条件断言 `count > 0`。改为 `if COUNT_REFILLS != 0 { assert!(count > 0); }` 后通过。
3. **双架构 `ltp-glibc` `fsync02` 报 `TBROK: EFBIG (27)`（`run.jgUsjQOe`）**：全量 24 组回归 48 组中 47 组及 20,485+ LTP 断言全绿，唯 `fsync02` 因 `data_capacity = 256 MiB` 而 `file_bytes = 128 MiB`，按 `statfs` 报告空间随机选中 `> 128 MiB` 写入触顶 `file_bytes`。将 `file_bytes` 对齐至 `256 MiB` 并同步更新 `tests/user/proc-stat.c` 后，最终全量回归 `run.d1RPrHdi` 双架构 `fsync02` 全绿。

## 4. 验证证据（离线比值不等同官网最终得分）

- **最终候选代码摘要**：基线 `fc040f1`（未提交工作树），`git diff -- kernel/src | sha256sum` = `20229e277f03b8f4df65225505164faccbaa050f761fd7344b731fe7cfee7187`。
- **本地门禁**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：通过。
  - `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**367/367** 宿主单测通过（含新增 `Heap` 游标与 `RamFs Inline1` 单测）。
  - `python3 -m unittest discover -s tests/regression -v`：**36/36** Python 回归通过。
  - 6 组 Clippy `-D warnings`（RV64/LA64 × `default`/`contest`/`contest,perf-profile`）：零告警通过。
- **双架构同机 ABBA（`lmbench,cyclictest` vs `fc040f1`，复用 `run.FXpNzNAV`）**：
  - 最终同机 ABBA：`run.jRMYSWwg`（RV64 `274 s -> 133 s`、LA64 `172 s -> 124 s`，双架构 `QEMU=0`）：
    - **`lat_fs remove`**：LA64 `1k/4k remove` 达 **`315k–337k`**（**`+68.3%～+73.4%`**，全面越过 `255k`/`126k` 官方基线）、`0k remove` **`326k–346k`**（`+46%`）、`10k remove` **`254k–263k`**（`+36%～+39%`）；RV64 `1k/4k remove` 达 **`217k–231k`**（**`+56.6%～+85.5%`**）；四列 `0k..10k create` 提升 **`+10%～+35%`**。
    - **`lat_ctx 2..96` & `Pipe latency`**：LA64 `lat_ctx 2p` **`10.78–10.98 µs`**（**`+39.1%～+48.1%`**）、`Pipe latency` **`22.18–22.80 µs`**（**`+43.0%～+44.7%`**）；RV64 `lat_ctx 2..96p` 全部压至 **`20.94–22.42 µs`**（**`+34.6%～+52.1%`**）、`Pipe latency` **`39.06–42.56 µs`**（**`+40.3%～+47.0%`**）。
    - **`Simple open/close`**：LA64 `2.82–2.95 µs`（`+29.9%～+36.7%`）、RV64 `4.51–4.68 µs`（`+39.2%～+40.1%`）；LA64 `fork+exit` `+7.5%～+18.3%`。
- **远端安全探针与全量 24 组双架构回归（固定容器镜像 `os-contest@sha256:8d501be5...`，1 GiB 单核，串行执行）**：
  - `ramfs-frame-check`：`run.38JukBhM`（退出 `0`，369/369 单测 + `RAMFS`/`MSYNC`/`SHARED`/`PERSISTENT` 探针全绿）。
  - `pthread-check`：`run.HaxlCapA`（退出 `0`，双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi-probe < 1.4 MiB`/`msync`/`fd`/`nofile`/`pipe-probe` 64-call 公平性全绿）。
  - `proc-stat-check`（`file_bytes = 256 MiB` 修复后复测）：`run.DZ4BuE2X`（退出 `0`，双架构 256 MiB / 2×128 MiB 配额与 `abi-probe` 全绿）。
  - **最终全量 24 组双架构回归 `default-entry-check run.FXpNzNAV`**：`run.d1RPrHdi`（`logs/default-entry.IO9Y0USY`，源码归档 `3552ef62d7954f0bbf2e6453cfeb77dac29c814e3d1e18433e2d89745d6d1c33`，`kernel-rv` `5b26e238eabd...`，`kernel-la` `b2f2dc9a580a...`，退出 `0`）：
    - **RV64**：`DEFAULT ENTRY PASS (riscv64)` **24/24**（`1688 s`，`libctest-musl = 217/217`，`lua = 9/9`，`ltp-musl = 5,064/0/0`，`ltp-glibc = 5,142/0/0`，堆 `2->2`、帧 `248971->248971` `balanced=true`）。
    - **LA64**：`DEFAULT ENTRY PASS (loongarch64)` **24/24**（`1641 s`，`libctest-musl = 217/217`，`lua = 9/9`，`ltp-musl = 5,089/0/0`，`ltp-glibc = 5,192/0/0`，堆 `2->2`、帧 `248895->248895` `balanced=true`）。
    - 四列 LTP 合计 **`20,487 passed / 0 failed / 0 broken`**（`ltp-musl = 10,153`、`ltp-glibc = 10,334`），双盘只读 SHA-256 校验通过。
    - 整盘 6 套件对照 Phase 29 `run.uJ7y02Cz`：加权指数 **`102.01 (+2.01%)`**，**`lmbench +5.5%`**（四列全正，`musl-la +10.9%`）、**`cyclictest +5.7%`**、**`iperf +1.5%`**、**`netperf +0.8%`**、**`libcbench +0.5%`**、`iozone -1.5%`（单次波动内无系统性回退）。

## 5. 已知限制与后续方向

- 离线 ABBA 与整盘比值不能直接等同官网最终得分；本阶段尚未提交推送至官网评测。
- `lat_ctx 16p..96p` 在 LA64 上仍受 LA464 8 路组相联 STLB 同虚址冲突限制；`glibc-la fork+execve` 仍因动态链接库段页数较多高于 RV64；`bw_file_rd io_only` 受 QEMU TCG 用户态求和循环限制。待本轮官网实测回填真实分项后再决定下一轮主攻方向。
