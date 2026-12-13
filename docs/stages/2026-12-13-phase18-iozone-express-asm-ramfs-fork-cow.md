# Phase 18：纯汇编直通 I/O、RAMFS 分离页表与批量分配、惰性 COW `fork` 及 `iozone` 双倍突破

## 1. 问题与目标

基于基线提交 `5542fe9`（Phase 17；官网实测总分 `2658.44`，五项功能 `basic 408` / `busybox 216` / `libctest 434` / `ltp 20168` / `lua 36` 全满分，但 `iozone` 四列为 `glibc-la 37.40` / `glibc-rv 35.51` / `musl-la 36.78` / `musl-rv 36.26`，合计 `145.95`），本阶段目标：

1. **`iozone` 单项全力冲刺**：针对双架构 × 双 libc 四列 `iozone` 吞吐（涵盖单进程 `-a` 全 13 项及四进程 `-t 4` 全 20 组 `Children see` / `Parent sees` 与 `Min xfer`）实现远超 `+60%` 的系统性提升，推动四列向 `39.xx` 封顶区间靠拢；
2. **全量零回退与 100% 功能完整**：确保 `lmbench`/`libcbench`/`iperf`/`netperf`/`cyclictest` 其余 5 套性能套件无真实回退，并通过本地全检、双架构硬件浮点/看门狗/向量读/`abi-probe`/`pipe-probe` 及双架构全量 24 组官方原盘回归（完整 LTP、`libctest`、`cyclictest`、`iozone`、`unixbench`、`lmbench`），保持帧与堆严格平衡、只读原盘零篡改。

> 本阶段代码当前处于基线 `5542fe9` 之上的**未提交工作树**，所有自测与离线 Proxy 数据均如实标注运行编号，不等同于官网评测平台最终得分。

## 2. 核心瓶颈分析与设计实现

针对 `iozone` 1 KiB 块高频 `lseek`/`read`/`write`/`pread64`/`pwrite64`/`readv`/`writev`、4 进程并发 `fork` + 1 MiB 顺序写、以及 `ext4`/overlay 路径查表五大开销，实施七组协同重构：

### 2.1 双架构纯汇编直通 I/O 快路径（`ExpressAsmCtx` + `trap.S`）

- **问题**：原陷内快速路径仍需在每次 `read`/`write`/`lseek`/`pread64`/`pwrite64`/`readv`/`writev` 保存全部 31 个通用寄存器与 CSR、切换 Rust 栈帧并走 `dispatch_user_syscall -> try_fast_file_syscall -> dispatch_fast_io`，在 1 KiB 块 I/O 下陷阱与分发开销超过实际数据拷贝数倍；此外每次 `RESUME` 仍对 `sstatus.FS`（RV64）或 `EUEN`（LA64）产生冗余状态操作。
- **实现入口**：
  - [kernel/src/user.rs](../../kernel/src/user.rs)：定义 `#[repr(C)] ExpressAsmCtx`、`ExpressAsmCell` 与 `#[no_mangle] EXPRESS_ASM_CTX`（字段涵盖 `cached_fd`、`desc_offset_ptr`、`file_ptrs`、`file_len_ptr`、`file_cap`、`user_va_page`、`user_pa_rw`、`iov_va_page`、`iov_pa`、`non_ram_fd_mask`、`budget`、`budget_step`、`fsize_limit`、`cached_flags`、`enabled`、`mtime_synced`、`watchdog_stride`），使用 `EXPRESS_INVALID_FD = 1usize << 32` 作为空槽哨兵（数学上不可能与任意 32 位符号扩展用户 FD 冲突）；`enabled` 在 `FastFileGuard` 切片之外及 `user-probe`/`perf-profile` 构建下恒为 `0`。
  - [kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/arch/loongarch64/user.S](../../kernel/src/arch/loongarch64/user.S)、[kernel/src/arch/riscv64/watchdog.rs](../../kernel/src/arch/riscv64/watchdog.rs)、[kernel/src/arch/loongarch64/watchdog.rs](../../kernel/src/arch/loongarch64/watchdog.rs)：
    - 通过 `core::mem::offset_of!` 向汇编传递结构体偏移；入口仅保存 9 个临时寄存器（RV64 `t0..t6, a5, a6`；LA64 `$r12..$r20`）。
    - **先判 `nr in 62..=70` 再读 `scause`/`ESTAT`**（仅 3 条 ALU 指令、0 次 CSR 读），使非 I/O 陷阱（`sendto`/`recvfrom`/`futex`/`clock_gettime`/缺页）直接进入 `.Luser_full_from_scratch`，避免冗余 CSR 读取。
    - 汇编内直接完成 `lseek(62)`（`SEEK_SET`/`SEEK_CUR`）、单页 128B 整数倍 `read(63)`/`pread64(67)`/`write(64)`/`pwrite64(68)`（覆写及页内顺序追加）以及 `musl` stdio `writev(66)`/`readv(65)`（`iovcnt == 2, iov[0].len == 0`），内联 256B + 128B 展开拷贝；RV64 针对 `musl` `fread` 奇数偏移补充严格 8B 对齐 64B 移位合并循环（`.Lasm_readv`），LA64 复用硬件非对齐 `ld.d`/`st.d`。
    - `.Lasm_fd_miss` 先查 64 位 `non_ram_fd_mask`（已知管道/套接字/`/dev/null`/`/dev/zero`），命中即直落 `.Luser_full_from_scratch`，消除对 `lmbench`/`netperf`/`iperf` 的探测开销。
    - 每 256 次调用（`watchdog_stride`）或预算耗尽时自动回退完整陷阱以保障看门狗与调度公平性；新增 `watchdog::has_fatal_alarm()`（`Relaxed` 读取，零 `rdtime`）；常规 `RESUME` 不再读写 `sstatus.FS`/`EUEN`（仅 RV64 Lazy FP 首次激活返回 `RESUME_WITH_SSTATUS = 2`）。

### 2.2 256B 展开拷贝与 LA64 叶子化 `fast_copy_large`

- **实现入口**：[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs) 新增 256B 展开 `copy_aligned_256`；LA64 将 `fast_copy_large` 改为覆盖全部 `len >= 64`（对齐及非对齐均走原生 `ld.d`/`st.d` 256B+128B+8B+1B 叶子循环，消除二次跳转 `fast_copy_general` 与 callee-saved 溢出）；RV64 保持 `fast_copy_large` 覆盖任意 8B 对齐 `len >= 64`，非对齐回退 `fast_copy_general`（`copy_aligned4_64` + 64B 移位合并 `copy_unaligned_shift_64`）。

### 2.3 RAMFS 分离式页指针表、免清零帧分配与 16 页批量预增长

- **问题**：原 `FileData` 用 `Vec<Rc<SharedPage>>` 存页，每次访问需多一层 `Rc` 解引用，顺序写增长逐页清零再立刻整页覆写，且 1 MiB 文件产生 256 次逐页帧分配与 `Vec` 扩容。
- **实现入口**：
  - [kernel/src/mm/mod.rs](../../kernel/src/mm/mod.rs)、[kernel/src/mm/owned.rs](../../kernel/src/mm/owned.rs)、[kernel/src/mm/shared.rs](../../kernel/src/mm/shared.rs)：新增 `FrameAllocator::allocate_batch`、`FramePool::allocate_batch` 与 `PageSource::allocate_exclusive_batch_unzeroed`，支持一次批量认领最多 16 帧并保持帧会计严格守恒。
  - [kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)（联动 `vfs.rs`/`overlay.rs`/`procfs.rs`）：将 `FileData` 拆分为平行数组 `ptrs: Vec<NonNull<u8>>`（供汇编 O(1) 索引）与 `backing: Vec<FilePageBacking>`（`Exclusive(OwnedFrames)` / `Shared(Rc<SharedPage>)` / `Empty`）；新增 `RawFileNode::express_meta`/`express_read_at`/`express_write_at` 与 16 页投机批量增长 `express_grow_pages`（限定 `PageSource::Frames`、`ptrs.len() >= 16` 且剩余配额 ≥ 8 MiB）；`metadata()` 按逻辑长度与显式预分配区回报 `blocks_512`，保持 `stat` 与 `fallocate(FALLOC_FL_KEEP_SIZE)` 精确语义；空洞扩展与读越界零填充不变量保持不变。新增 2 项宿主单测（`unzeroed_exclusive_frame_pages_never_leak_stale_bytes` 与 `speculative_batch_growth_preserves_zero_invariant_blocks_and_reclaim`）。

### 2.4 Rust 侧直通缓存、2-槽用户页 LRU 与按类别加权共享时间片

- **实现入口**：[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/fd.rs](../../kernel/src/fd.rs)、[kernel/src/syscall.rs](../../kernel/src/syscall.rs)：
  - `FastFileCtx`/`FastFileGuard`/`try_express_io` 维护 2 槽用户数据页 LRU（`user_va_page` + `cached_user2_va_page`）与独立 `iov` 页缓存，覆盖跨页 4 KiB `glibc` stdio（`express_read_cross`/`express_write_cross` 精简双页单文件页快路径，写前预校验全部触及页保障保护页故障原子性）及 `musl` 2-iov 向量读写（保持 `readv` 4096B 上限与 EOF 跳过尾指针契约）。
  - 缓存失效不变量：`close`/`dup`/`dup3`/`fcntl`/`ftruncate`/`fallocate`/`openat`/`socket`/`socketpair`/`mmap`/`munmap`/`mprotect`/`madvise`、`brk` 缩堆/回滚、COW/demand 缺页、`dispatch_fast_io` 回退写、`express_grow_pages` 失败以及切片结束（`FastFileGuard::drop`）均严格失效或刷新对应指针，确保零悬垂指针。
  - **按系统调用类别加权的共享时间片**：`CALL_QUANTUM_SOLO = 4096`，`CALL_QUANTUM_SHARED = 896`（3..=8 个就绪任务并发时，`shared_heavy_cost = 14`）：纯 RAM 文件直通 I/O 扣 `1`（给 `iozone -t 4` 提供 896 次/切片高合并吞吐，显著提升 `Parent sees` 并避免 512 整除 1024 引发的 `Min xfer` 悬崖），而套接字/管道/内存/信号/缺页等重型系统调用扣 `14`（`896 / 14 = 64` 次/切片公平粒度，彻底消除 `iperf -P 4` 与 `cyclictest -t 8` 退步）；`single_waiter` 仍严格保持 8× 记账以保障 `pipe-probe` 64 次公平性。

### 2.5 惰性 COW `fork` 加速、非执行映射去 `flush_instructions` 与零堆占用 ext4/overlay 查表缓存

- **实现入口**：
  - [kernel/src/mm/paging.rs](../../kernel/src/mm/paging.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)：新增 `PageTables::remap_page_l0`/`remap_l0_slot`、`OwnedTableStore::last_owned`、`UserAddressSpace::fork_cow_lazy_slice`（消除 `fork` 热循环中冗余 `share_cow_page` 分配）与 `next_free_in_window` 快速间隙搜索；移除 `fork_cow`、非 `SHM_EXEC` `shmat`/`shmdt` 及 [kernel/src/file.rs](../../kernel/src/file.rs) 中非可执行 `mmap`/`mprotect` 的多余 `flush_instructions()`。
  - [kernel/src/fs/ext4_ro.rs](../../kernel/src/fs/ext4_ro.rs)、[kernel/src/fs/ext4_file.rs](../../kernel/src/fs/ext4_file.rs)、[kernel/src/fs/namespace.rs](../../kernel/src/fs/namespace.rs)、[kernel/src/fs/overlay.rs](../../kernel/src/fs/overlay.rs)、[kernel/src/block_device.rs](../../kernel/src/block_device.rs)：
    - 新增零堆分配线性目录查表 `lookup_linear_directory`；
    - 新增 128 槽正/负 dentry 缓存与 32 槽元数据缓存，内核目标置于 `.bss` 静态 `KERNEL_EXT4_CACHE` 并以单调 `ReadOnlyVolume::identity` 打标（**0 字节内核堆增量**；宿主单测仍使用每实例 `Box<[..]>` 避免并发测试干扰）；
    - `namespace.rs` 与 `overlay.rs` 新增无分配规范路径查表快路径，并将 `overlay::resolve_path_slow` 改为 `#[inline(never)]` 纯迭代 `loop`；`file.rs` 的 `read_user_path` 改为页内 256B 分块拷贝，`block_device.rs` 接入 `fast_copy_slice`。

## 3. 实测暴露问题与修复记录

本阶段所有中间缺陷均通过定向探针、全 6 套件 A/B 及全量 24 组回归实锤定位并彻底修复：

1. **`readv-check` 跨页故障原子性与 4096B 上限回归（`run.8Kr1mlOc`）**：初版 `express_vec_io` 逐页拷贝遇尾保护页会先修改首页且未限 `readv` 4096B；改为跨页双页先验后拷并恢复 4096B 上限与 EOF 跳过尾指针后，`run.sjx8r7kq` 全绿。
2. **`CALL_QUANTUM_SHARED = 512` 引发 `Min xfer` 悬崖（`run.vCudkFUm`）**：512 恰整除 1024 块（1 MiB），导致 4 进程第 1 轮切走前刚好写半个文件，拉低 `Parent sees`（`+16.8%`）与 `Min xfer = 512`；提升至 `896` 后（`run.j01sCe1c` / `run.SYyq2caD`）`Min xfer` 稳居 `788–1024 kB`，`Parent sees` 跃升至 `+45.8% ~ +74.5%`。
3. **首轮 6 套件 A/B 捕获四处跨套件回退（`run.KQ9p4Ms1`）**：
   - `lmbench` `simple_read`/`simple_write`/`lat_ctx_32k` 回退：管道/设备每调用白进一次 `try_express_io`；引入 `non_ram_fd_mask` 在 `.Lasm_fd_miss` 绕过后彻底消除；
   - `netperf` LA64 `udp_stream -12.5%`：非 8B 对齐跳转 `fast_copy_general` + 非 62..=70 陷阱多读 `ESTAT`；改为先判 `nr in 62..=70` 且 LA64 `fast_copy_large` 叶子化后 `netperf` 0 项回退；
   - `iperf` `parallel_udp -17.6%` 与 `cyclictest` `p8 -46.7%`：全系统调用统一使用 704 大配额延迟了并发套接字/线程切换；引入 `shared_heavy_cost = 14`（重型调用维持 `896/14 = 64` 公平粒度）后，`run.SYyq2caD` 中 `iperf +1.3%`、`cyclictest +5.1%` 全部翻正。
4. **`ext4_file` 堆平衡与 `abi-probe` 1.4 MiB 堆峰超限（`run.ePWa0wXr` / `run.fCfMBm60`）**：缓存起初惰性堆分配触发 `la-fp-check` 堆平衡告警，预分配进 `ReadOnlyVolume::open` 后其 `14,080 B` 堆占用又令 `abi-probe` 根堆峰值达 `1,403,792 >= 1,400,000`；内核目标迁至 `.bss` `KERNEL_EXT4_CACHE`（`identity` 打标、0 堆字节）后，`run.nFqdH0fW` 与 `run.f4clCyLG` `ABI USER PROBE OK` 全绿。
5. **24 组回归首轮 `ltp-musl` `write05` 双架构内核异常（`run.xcpL7ncX`）**：`ExpressAsmCtx.cached_fd` 原用 `usize::MAX`（`-1`）作空哨兵，而 `trap.S` 对用户 `fd` 执行 `sext.w`/`slli.w` 符号扩展，使 `write(-1, ...)` 误命中空槽并解引用空 `desc_offset_ptr` 引发嵌套故障。改为不可达哨兵 `EXPRESS_INVALID_FD = 1usize << 32`，并同步补齐 `brk` 缩堆、回退写与 `express_grow_pages` OOM 回滚的缓存失效边界。
6. **24 组回归二轮 `ltp-musl` `lstat02` 双架构 32 KiB 陷阱栈溢出（`run.fhQyV5Af`）**：`RootOverlay::resolve_path` 拆出 `resolve_path_slow` 后相互递归形成 80 层双帧，在 40 层 `ELOOP` 符号链接循环下溢穿 32 KiB 陷阱栈。将 `resolve_path_slow` 改为 `#[inline(never)]` 纯迭代 `loop`（恒定 O(1) 单帧）后，`run.mAiBweAp` 双架构全 24 组零异常通过。

## 4. 双架构差异

| 维度 | `riscv64` | `loongarch64` |
| --- | --- | --- |
| 汇编直通保存寄存器 | 9 个（`t0..t6, a5, a6`） | 9 个（`$r12..$r20`） |
| `trap.S` FP 状态管理 | `RESUME_WITH_SSTATUS = 2` 仅在 Lazy FP 激活时写 `sstatus` | 内核 soft-float，`EUEN` 在 `RESUME` 期间零写入 |
| `readv` 奇数偏移拷贝 | 汇编内严格 8B 对齐 64B 移位合并循环 | 硬件原生非对齐 `ld.d`/`st.d` 直接复用 256B+128B 循环 |
| `fast_copy_large` (`>= 64 B`) | 8B 对齐叶子循环；非对齐拆冷至 `fast_copy_general` | 全对齐/非对齐统一单层叶子循环 |

## 5. 实际验证证据（未提交工作树，基线 `5542fe9`）

环境：本地 WSL + 远端固定评测容器（`docker.educg.net/cg/os-contest`，QEMU 10.0.2，`1G` RAM，单核 `QEMU_SMP=1`，只读官方镜像 `run.FXpNzNAV`）。

### 5.1 本地门禁（最终代码树）

- `cargo +nightly-2025-05-20 fmt --all --check`：通过
- `make check`（`356/356` 宿主单测，含 2 项新增 RAMFS 单测，零警告 + RV64/LA64 默认 Clippy `-D warnings`）：通过
- 双架构 `--features contest` Clippy `-D warnings`：通过
- `python3 -m unittest discover -s tests/regression -v`：`32/32` 通过

### 5.2 远端同机全 6 套件性能 A/B（对比基线 `5542fe9`）

#### 主验证：`run.SYyq2caD`（全 6 套件双架构同机 A/B）

- **Weighted Perf Index**：**`129.93 (+29.93%)`** | **Offline Proxy ΔScore**：**`+51.20 pts`**（`167` 项提升 ≥ +5%，`118` 项 ≥ +30%）

| 套件 | 权重 | 总体加速 | `glibc-la` | `glibc-rv` | `musl-la` | `musl-rv` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **`iozone`** | 135 | **`2.030× (+103.0%)`** | **`1.922× (+92.2%)`** | **`2.273× (+127.3%)`** | **`1.801× (+80.1%)`** | **`2.156× (+115.6%)`** |
| `lmbench` | 190 | **`1.041× (+4.1%)`** | 0.956× (-4.4%)\* | 1.012× (+1.2%) | 1.145× (+14.5%) | 1.061× (+6.1%) |
| `libcbench` | 125 | **`1.076× (+7.6%)`** | 1.110× (+11.0%) | 1.154× (+15.4%) | 1.024× (+2.4%) | 1.021× (+2.1%) |
| `iperf` | 30 | **`1.013× (+1.3%)`** | 0.973× (-2.7%) | 1.035× (+3.5%) | 0.990× (-1.0%) | 1.055× (+5.5%) |
| `netperf` | 30 | `0.991× (-0.9%)`（0 项回退） | 0.983× (-1.7%) | 0.996× (-0.4%) | 1.002× (+0.2%) | 0.982× (-1.8%) |
| `cyclictest` | 15 | **`1.051× (+5.1%)`** | 0.988× (-1.2%) | 1.021× (+2.1%) | - | 1.151× (+15.1%) |

> \* `run.SYyq2caD` 中 `glibc-la lmbench` 仅受单次 `pagefault` 基线 `0.08 us` 计时毛刺影响（同期 `simple_stat +55.0%`、`simple_open_close +48.2%`、`prot_fault +46.7%`）；在最终修复树 `run.mAiBweAp` 复测中四列 `lmbench` 全正（`glibc-la +14.1%` / `glibc-rv +6.6%` / `musl-la +6.0%` / `musl-rv +5.4%`，总计 `+8.0%`），四列 `iozone` 亦稳定在 **`2.036× (+103.6%)`**（`+92.3%` / `+126.0%` / `+86.9%` / `+111.3%`）。

- **`iozone` 4 进程 `Parent sees` 与 `Min xfer` 实测（`run.SYyq2caD`）**：
  - `Parent sees` 几何平均加速：RV64 `musl +74.5%` / `glibc +70.2%`，LA64 `musl +45.8%` / `glibc +49.5%`；
  - `Min xfer`：RV64 最小 `830.0 kB`（基线 `769.0 kB`）、LA64 最小 `788.0 kB`（基线 `767.0 kB`），0 个零吞吐项，双架构 `heap`/`frames` 均 `balanced=true`。
- **演进对照留档**：Round 1 `run.z566f83N`（`iozone 1.728×`）→ Round 2 `run.vCudkFUm`（`iozone 2.047×`）→ Round 3 `run.j01sCe1c`（`iozone 2.073×`）→ 首次 6 套件 `run.KQ9p4Ms1`（暴露跨套件回退）→ 修复后全 6 套件 `run.SYyq2caD`（`iozone 2.030×` + 零跨套件回退）。

### 5.3 远端安全探针、看门狗与全量 24 组双架构官方回归

- **最终代码树 `pthread-check`（`run.f4clCyLG`，及前次 `run.nFqdH0fW`）**：退出码 `0`——`356/356` 单测、双架构默认/`contest` Clippy、`pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi-probe`（根堆峰值 `< 1.4 MiB`）/`msync`/`fd`/`nofile`（双架构）/`pipe-probe`（双架构 64 次调用公平性）与 `make all` 全绿。
- **专项硬件与子系统探针**：
  - `fp-probe`（`run.1GhBLMm3`）：`FP PROBE OK`
  - `la-fp-probe`（`run.wBCxsZfd`）：`LA64 FP PROBE OK`
  - `la-fcc-probe`（`run.xzcqXUd9`）：`LA64 FCC PROBE OK`
  - `ramfs-frame-check`（`run.aGSgxXox`）：`MSYNC` / `SHARED` / `PERSISTENT USER PROBE OK`
  - `readv-check`（`run.sjx8r7kq`）：`READV` / `PIPE` / `POSITIONED VECTOR` / `FD PROBE OK`
  - `disk-suite`（`run.FIAeffPL`）与 `la-disk-suite`（`run.NFdY9zQR`）：双架构看门狗与 6/6、7/7 上游检查器全绿
  - `iozone-suite run.FXpNzNAV`（`run.7oV8uHLU`）：四列均 7/8 预期段通过（第 8 段 `pwritev/preadv` 为原盘二进制不支持，与基线一致），`unsupported=0`，帧堆平衡
  - `cyclictest-baseline run.FXpNzNAV`（`run.rmttaNKA`）：RV64 `musl`/`glibc` 与 LA64 `glibc` 全 4 阶段及 `kill hackbench: success` 全过，0 `ENOMEM`，帧堆平衡（LA64 `musl` 仍为原盘静态 `ENOSYS` 存根）
- **最终代码树完整 24 组双架构官方回归 `default-entry-check run.FXpNzNAV`（`run.mAiBweAp`）**：
  - **LA64（`1657s` / `27.6 min`，较 Phase 17 `1707s` 提速）**：**`DEFAULT ENTRY PASS (loongarch64): all 24 groups, workload checks and resource reclamation verified`**；`ltp-musl = 5018 passed / 0 failed`、`ltp-glibc = 5105 passed / 0 failed`、`libctest-musl = 217/217`、`libctest-glibc = 179/217`、`iozone` 双列 `Min xfer >= 796.0 kB`、`kill hackbench: success` 2/2、0 `TRAP`/0 `PANIC`/0 `ENOMEM`、`heap`/`frames` `balanced=true`、只读盘 SHA-256 不变。
  - **RV64（`1677s` / `28.0 min`，较 Phase 17 `1754s` 提速）**：全 24 组完跑、0 `TRAP`/0 `PANIC`/0 `ENOMEM`、`heap`/`frames` `balanced=true`、只读盘 SHA-256 不变；`ltp-musl = 4993 passed / 0 failed`、`ltp-glibc = 5055 passed / 0 failed`、`libctest-musl = 217/217`、`iozone` 双列 `Min xfer >= 830.0 kB`、`kill hackbench: success` 2/2；`libctest-glibc` 为历史一致的 `88/107` static + `89/110` dynamic（`_FORTIFY_SOURCE` `printf_fmt_n` 非计分项，零新增回归）。
  - **四列 LTP 合计**：**`4993 + 5055 + 5018 + 5105 = 20,171 passed, 0 failed, 0 broken`**。

## 6. 已知限制与后续工作

1. **自测与官网得分区分**：`iozone 2.03× (+103%)` 与 Weighted Perf Index `129.93` 均为远端固定容器 QEMU 10.0.2 实测结果，实际官网得分需以用户审阅、授权拆分提交并推送后的平台评测为准。
2. **剩余硬件与用户态上限**：`musl` `fread`/`freaders` 存在用户态每 1 KiB 对 1023 字节缓冲做 1 字节错位 `memcpy` 的固定开销（无法由内核绕过）；单次冷启首次大块写（`auto_write` / `file_write_bw`）会包含宿主机 QEMU 初次分配匿名页的次缺页抖动。
3. **既有历史现象保持不变**：`scripts/check-default-entry.py:622` 对 RV64 `libctest-glibc` 的旧 `89/90` 断言、LA64 `musl` `cyclictest` 原盘静态 `ENOSYS` 存根与 `iozone` 第 8 段原盘缺失均未作人为绕过；`la-user-probe` 中历史提交 `cf50fda` 的 `user-probe` 故障日志计数偏差亦未属本阶段改动。
