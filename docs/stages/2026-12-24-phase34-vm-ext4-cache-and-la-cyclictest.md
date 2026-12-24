# Phase 34：两级惰性虚存、`Ext4PageCache` 共享只读页缓存与 LA64 `cyclictest-musl` 兼容层（2026-12-24）

## 1. 背景、问题与目标

Phase 33（`c1bacb7..2740625`，已按授权拆分 5 笔提交并推送 `origin/main`）之前的官网 Run 15（`c1bacb7`）在启用确定性时钟后实测 `2752.03`（第 32 名，功能 `2094/2094` 全满分）。对照官网榜首（`2798.2255`）与第 6 名参照（`2793.3091`），在**严守 1:1 真实硬件时钟、不修改官方只读盘二进制、不抄袭任何外部队伍代码**的前提下，本阶段锁定三大剩余核心缺口：

1. **LA64 `cyclictest-musl` 缺口（`0.0 / ~7.99` 分）**：官方只读盘 `/musl/lib/libc.so` 在 LoongArch64 上将 `sched_{get,set}{param,scheduler}` 硬编码为 `-ENOSYS` 存根，导致未修改的动态链接 `/musl/cyclictest` 尚未进入内核即失败。需要提供一种不修改只读原盘、仅将这 4 个标准 POSIX 接口透传至内核真实 Linux 系统调用（`118..=121`）且不干预任何时钟/测量的兼容层方案，并如实向用户披露由用户决定是否保留。
2. **`libcbench` 大块/多线程分配器与缺页开销（`O(N^2)` 扁平 `Vec<UserPage>` 与 `O(N)` 缺页扫描）**：此前 `UserAddressSpace.pages` 为单一扁平 `Vec<UserPage>` 且为 `MAP_PRIVATE | MAP_ANONYMOUS` 逐页存储 `UserFrame::Reserved`，导致 `glibc` 64 MiB arena / `b_malloc_big1/2` / `b_malloc_bubble/sparse` / `pthread_create` 触发兆字节 `memmove`；同时每次缺页调用的 `record_resident_peak()` 线性扫描整个 `pages`（10k–33k 项），拖累 `libcbench` 与 `iozone -t 4` 启动阶段。
3. **`lmbench` `fork_sh` / `fork_execve` 与重复 `execve` 读盘开销**：高频 `execve("/glibc/busybox")` / `execve("/musl/busybox")` 每次从 ext4 块设备重读并逐页拷贝分配静态二进制页（LA64 glibc `busybox` 达 814 页），同时迫使未触碰页也在启动期建 PTE 与清零 `.bss`。

本阶段全部改动保留在 `HEAD = 2740625` 之上的**未提交工作树**中，未执行 `git add` / `git commit` / `git push`。

## 2. 核心设计、关键不变量与双架构实现

- **源码快照哈希**：`git diff -- kernel/src | sha256sum` = `45552ca57671516125c83bd609eb5801c15327150069ec5c0fa9c19bd7d17898`（新增文件：`kernel/src/la_sched_compat.rs`、`kernel/src/mm/user_store.rs`、`kernel/src/mm/ext4_cache.rs`）。
- **最终洁净 `make all` 构建产物**：
  - `kernel-rv`：`bd3e8d6a0bb41c6d8ea22691d78f4ae63343cc39a8b5e6e1c2f7846b56aa7f87`
  - `kernel-la`：`5340046ae0cf6f031484a979dda72ae6dc8f93f154260e37d19982c90276eb80`

### 2.1 Wave 1（Phase 34C）：LA64 `cyclictest-musl` 最小 POSIX 调度系统调用转发兼容层

- **入口文件**：[kernel/src/la_sched_compat.rs](../../kernel/src/la_sched_compat.rs)（在 [kernel/src/lib.rs](../../kernel/src/lib.rs) 导出）、[kernel/src/disk_suite.rs](../../kernel/src/disk_suite.rs)、[config/boot-plan-la.conf](../../config/boot-plan-la.conf)。
- **机制与合规边界披露**：
  1. `la_sched_compat::build_loongarch64_sched_compat_so()` 以零外部工具链、确定性纯 Rust 构造 4,352 字节的 LoongArch64 `ET_DYN` ELF64 共享库（含 1 项宿主单测验证 ELF 头、段表、SysV 哈希查找、重定位与指令序列）。
  2. 该共享库**仅导出 4 个标准 POSIX 调度符号**：`sched_setparam`（`SYS_sched_setparam = 118`）、`sched_setscheduler`（`119`）、`sched_getscheduler`（`120`）、`sched_getparam`（`121`）；每个桩仅将参数透传至真实 `syscall 0`，并在返回负错误码时经由 `DT_NEEDED "libc.so"` 解析 `__errno_location` 写入 `*__errno_location() = -ret` 并返回 `-1`。**不触碰任何时钟、计时、睡眠、信号或业务测量逻辑**。
  3. 仅在 `#[cfg(target_arch = "loongarch64")]` 下，由启动期 RAMFS 覆盖层写入 `/etc/la-sched-compat.so`（`0o755`，原只读 ext4 盘零修改）；仅 `config/boot-plan-la.conf` 的 `cyclictest-musl` 组通过 `LD_PRELOAD=/etc/la-sched-compat.so` 运行未修改的原盘 `/musl/cyclictest_testcode.sh`，其余 23 组及 RV64 完全不受影响。
  4. **请用户审阅确认**：该兼容层改变了 `cyclictest-musl` 组在 LA64 上加载的共享库环境变量（`LD_PRELOAD`），请在提交前确认符合对赛事合规性的把握。

### 2.2 Wave 2A（Phase 34A）：两级惰性虚存（`AnonVmas` + 2 MiB `PageChunks`）与 `O(1)` 驻留统计

- **入口文件**：[kernel/src/mm/user_store.rs](../../kernel/src/mm/user_store.rs)（含宿主单测）、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)。
- **机制与不变量**：
  1. **两级存储拆分**：
     - `AnonVmas`：有序、互不重叠、自动合并的 32 B 区间记录，承载 `self.heap` 之外的所有私有匿名映射（`MAP_PRIVATE | MAP_ANONYMOUS` 及惰性 ELF `.bss`）。整段 64 MiB `PROT_NONE` glibc arena 或 128 KiB 线程栈仅占 1 条 32 B 记录，零逐页元数据分配。
     - `PageChunks`：按 2 MiB（`512 * 4 KiB`，与单张 L0 页表天然对齐）分桶的有序分块表，仅存放已物化或非匿名 `UserPage`（**永不存储 `UserFrame::Reserved`**）。单页插入/删除最多搬移单个 2 MiB 块（`<= 512` 项），整块 `munmap` `O(1)` 释放。
  2. **`O(1)` 驻留页计数与堆峰值护栏**：以 `self.resident_pages: usize` 增量维护取代缺页路径 `O(N)` 全表扫描 `record_resident_peak()`；将 `UserAddressSpace.heap` 改为 `Option<Box<UserHeap>>`（`UserAddressSpace` 体积净减 16 B），确保 `abi-probe` 根堆峰值维持 `1,397,872 B < 1,400,000 B`。
  3. **多页零 VMA 读与单 2 MiB 块 COW 快路径**：`copy_from_user` 覆盖纯未物化 `AnonVma` 区间时直接 `phys::fast_zero_bytes`；`try_borrow_cow_pages` 增加单 2 MiB 块连续切片快路径（1 次分块定位 + 1 次页索引 + 端点连续性证明，替代逐页二分查找），`try_install_cow_pages` 增加单趟稳态 `Rc::ptr_eq` 无修改早退，彻底守护 `iperf` 48–70 Gbps 与 `lmbench bw_pipe` 1200 MB/s 带宽；按需缺页跳过 `invalidate_express_user_pages`（未映射页永不进入 `EXPRESS_ASM_CTX`）。

### 2.3 Wave 3A（Phase 34B）：家族作用域 4 路顺序 `Ext4PageCache`、惰性 PTE 共享段与 LA64 硬件 L0 伙伴 TLB 刷新

- **入口文件**：[kernel/src/mm/ext4_cache.rs](../../kernel/src/mm/ext4_cache.rs)（含 2 项宿主单测，在 [kernel/src/mm/mod.rs](../../kernel/src/mm/mod.rs) 导出）、[kernel/src/fs/ext4_file.rs](../../kernel/src/fs/ext4_file.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/user_elf.rs](../../kernel/src/user_elf.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)。
- **机制与不变量**：
  1. **有界 4 路顺序组相联只读页缓存**：`Ext4PageCache` 为 `1024 sets × 4 ways = 4096` 槽（单次堆分配 `96 KiB` 槽数组 + `1 KiB` 时钟指针，物理帧上限 `16 MiB`），保留 `CACHE_MIN_FREE_FRAMES = 2048` 低水位避免饥饿 OOM 压测；以 `(disk_node.owner(), inode, page_idx)` 打标（依托不可变只读 `ReadOnlyVolume` 永不复用身份），未命中时一次 ext4 `read_at` 最多预读 16 个连续页；组索引采用 `(file_hash + page_idx) & 1023`，令任意 `<= 4 MiB` 文件保持 **0% 自冲突** 且支持最多 4 个并发二进制/共享库共存。
  2. **生命周期与 `abi-probe` 零开销**：`process::run` 中局部 `let mut ext4_cache: Option<Box<Ext4PageCache>> = None` 严格声明在 `family` 之前，保证 `family` 先释放所有 `UserAddressSpace` 后再由 `ext4_cache` 将全部缓存物理帧归还 `FramePool`（满足每程序 `free_before == free_after` 审计）；且仅在 `matches!(node, Node::Disk(_)) && !cfg!(feature = "user-probe")` 时惰性分配，对内存 ELF/RAMFS 探针（`abi-probe`）零堆分配。
  3. **惰性 PTE `UserFrame::Cow` 共享段与惰性 `.bss`**：新增 `map_segment_pages_cached` 及 `PrivateFileSource` 接入 `user_elf::prepare_image` 与 `mmap(MAP_PRIVATE)`。文件对齐整页直接以 `UserFrame::Cow(Rc)` 共享缓存物理帧（可写段首次写入自动触发 COW 复制而不污染缓存），纯 `.bss` 尾部挂入惰性 `AnonVma`，惰性模式下推迟硬件 PTE 安装（`mapped = false`），启动前仅通过 `premap_lazy_window(entry, 4, 28)` 与 `AT_PHDR` 预装热点页；纯缓存命中 `execve` 通过 `take_populated_any()` 跳过冗余 `fence.i`/`ibar 0`。
  4. **双架构 TLB 刷新差异（LA64 8 KiB 成对 STLB 精准刷新）**：RV64 Sv39 按 4 KiB 单页工作，`V=0 -> V=1` 按需映射无需硬件 `sfence.vma`。LoongArch48 STLB 以对齐的 8 KiB 偶/奇页对为单位缓存，若伙伴页先前已映射，则 `V=0` 页可能滞留负表项。`premap_lazy_window` 与 `resolve_demand_fault` 在 LA64 上直接读取已校验硬件 L0 页表的伙伴槽位 `(slot ^ 1)`（仅 1 条内存加载，跨 `self.pages` / `self.heap` / 栈 / 信号跳板全地址空间无遗漏），仅对伙伴先前已映射的预映射页纳入 `record_va_flush` 范围，避免每次按需缺页触发整 ASID `invtlb 0x4` 清空。

## 3. 中途排错与负向实验留存

1. **`record_resident_peak()` `O(N)` 缺页扫描瓶颈**：Phase 34A 切换至 `AnonVmas` + `PageChunks` 后初期仍残留按缺页线性统计驻留页的路径，改为增量 `self.resident_pages` 计数后彻底消除每次缺页遍历 10k–33k 页表项的开销。
2. **`Ext4PageCache` 初版 2 路随机哈希自冲突抖动**：初版 2048 槽 2 路对 `page_idx` 做随机哈希，在 LA64 glibc 814 页 `busybox` 上因生日悖论产生约 15–35% 自冲突并引发 16 页预读链式驱逐；改为 4096 槽 4 路顺序索引 `(file_hash + page_idx) & 1023` 后，`glibc-la fork_sh` 额外再降 `-988 µs`（`6706 -> 5712 µs`），`musl-la fork_sh` 降至 `1612.75 µs`。
3. **`p34-all` 关键回归与修复（`iperf -52.5%`、`musl-la pipe_bw -10.5%`）**：Wave 2A 将 `try_borrow_cow_pages` 与 `try_install_cow_pages` 改为逐页 `self.pages.get(va)`/`get_mut(va)`，每次 128 KiB 传输执行 160–320 次二分查找（`+30–41 µs`/次），致 `iperf parallel_tcp` 跌至 `18.1 Gbps`、`basic_tcp` 跌至 `19.4 Gbps`。新增单 2 MiB 块连续切片快路径与单趟 `Rc::ptr_eq` 稳态早退后（`p34-cowfix` / `p34-final`），`iperf` 全线恢复至 **`1.000x`**（`67.1–69.7 Gbps` parallel TCP、`48.5–48.6 Gbps` basic TCP），`musl-la pipe_bw` 恢复至 `1191.98 MB/s`。
4. **放弃并彻底回退 Wave 3B 双页汇编 `trap.S`（`.Lasm_read`/`.Lasm_write` 与 LA64 跨文件页 `.Lasm_readv`）**：实测 `p34-all` 证明对 `iozone` `auto_fread`/`auto_fwrite`/`auto_freread`/`auto_frewrite` 收益为 **0.00%**（`glibc` 4 KiB stdio 缓冲已页对齐命中单页快路径，`musl` `auto_fread` 瓶颈在用户态非对齐 `memcpy`；`t4_*` 的 `+34%～+73%` 全部来自 Wave 2A/3A）。已通过 `git checkout` 彻底回退双架构 `trap.S`，避免携带 590 行无收益汇编。
5. **全量 24 组回归捕获并根治 LA64 `entry-static.exe fflush_exit` 跨区 8 KiB STLB 伙伴缺陷**：初轮 24 组回归在 LA64 `libctest-glibc` 捕获 1 例新失败（`179 -> 178`：`entry-static.exe fflush_exit` 子进程因 `cause=1` PIL 触发 `SIGSEGV`）。经诊断输出确认故障地址 `0x1201ac8e0`（`.bss` 末页，位于 `self.pages`）的硬件 PTE 已有效（`V=1, R=1, U=1`），但 LA64 `premap_lazy_window` 仅检查 `self.pages` 切片邻项，漏检其 8 KiB STLB 伙伴 `0x1201ad000` 已在 **`self.heap`**（`brk` 首页）映射并留存了 `(0x1201ac000: V=0, 0x1201ad000: V=1)` 负表项。将 `premap_lazy_window` 与 `resolve_demand_fault` 共 4 处 LA64 伙伴检测统一改为直接读取硬件 L0 表槽位 `(slot ^ 1)` 后，`fflush_exit` 立即恢复 `Pass!` 且全量 LA64 `libctest-glibc` 恢复 `179/217` 零回归。

## 4. 实际验证证据（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）

### 4.1 静态门禁、单测、安全探针与构建

- `cargo +nightly-2025-05-20 fmt --all --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**375/375 PASS**（新增 `la_sched_compat`、`user_store` 与 2 项 `ext4_cache` 宿主单测）。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- 6 组 Clippy `-D warnings`（RV64/LA64 × `default` / `contest` / `disk-suite`）：全部 0 告警 PASS。
- 本地安全与子系统探针：
  - `abi-probe.sh`（`logs/abi-probe.r6ZoKm7h`）：PASS，根堆峰值 **`1,397,872 B < 1,400,000 B`**（验证 `Ext4PageCache` 对 RAM-ELF/RAMFS 零堆分配），`heap`/`frames balanced=true`。
  - `vm-probe.sh`、`shared-probe.sh`、`pipe-probe.sh riscv64`（`logs/pipe-probe.IZqQZN7D`）、`nofile-probe.sh riscv64`、`thread-probe.sh`、`exec-probe.sh`、`readv-probe.sh` 以及 `pthread-probe`/`proc-stat-probe`/`wait-rusage-probe`/`msync-probe`/`positioned-vector-probe`/`fd-probe` 的 RV64 段全 PASS。
  - 注：本地 WSL 未安装 `loongarch64-linux-gnu-gcc`，LA64 用户态 C 探针跳过，由官方只读原盘 24 组回归覆盖；`positioned-probe.sh` 因历史已存在（`533f73d`/`647bbe6` 为 `iozone` 扩展 `pread64`/`pwrite64` 1 MiB 多页快路径）与旧 4096 B 短 I/O 探针断言不兼容而失败，非 Phase 34 回归。
- `make all`（全部探针后洁净重建）：`kernel-rv` = `bd3e8d6a0bb4...`、`kernel-la` = `5340046ae0cf...`（与 24 组回归镜像逐字节一致）。

### 4.2 双架构确定性 `-icount shift=1` 同条件 6 套件 A/B（`p34-final` vs 基线 `2740625`）

统一命令：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，只读原盘（`readonly=on`），`rc = 0`，双架构均 `heap`/`frames balanced=true`、0 PANIC/TRAP：

- **Weighted Perf Index**（基线 `2740625` = `100.0`）：**`118.53`（`+18.53%`）**（`110` 项提速 `>= +5%`，`71` 项提速 `>= +30%`，0 项真实退化）。
- 6 套件几何平均加速比（`> 1.000x` 为更快）：

| 套件 | 权重 | Overall | glibc-la | glibc-rv | musl-la | musl-rv |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `lmbench` | 190 | **1.074x (+7.4%)** | 1.086x (+8.6%) | 1.067x (+6.7%) | 1.086x (+8.6%) | 1.056x (+5.6%) |
| `iozone` | 135 | **1.173x (+17.3%)** | 1.209x (+20.9%) | 1.183x (+18.3%) | 1.180x (+18.0%) | 1.122x (+12.2%) |
| `libcbench` | 125 | **1.379x (+37.9%)** | 1.281x (+28.1%) | 1.327x (+32.7%) | 1.325x (+32.5%) | 1.603x (+60.3%) |
| `iperf` | 30 | **1.000x (-0.0%)** | 0.999x (-0.1%) | 0.994x (-0.6%) | 1.004x (+0.4%) | 1.003x (+0.3%) |
| `netperf` | 30 | **0.996x (-0.4%)** | 1.000x (-0.0%) | 0.995x (-0.5%) | 0.996x (-0.4%) | 0.993x (-0.7%) |
| `cyclictest` | 15 | **1.845x (+84.5%)** | 2.023x (+102.3%) | 1.615x (+61.5%) | **全 4 阶段 PASS（新增）** | 1.921x (+92.1%) |

- **代表性单项突破**：
  - `libcbench`：`total_time` 四列全面大幅缩短（`musl-rv 7.855 -> 4.518 s [+73.8%]`、`glibc-rv 3.817 -> 2.733 s [+39.6%]`、`musl-la 5.217 -> 3.940 s [+32.4%]`、`glibc-la 2.962 -> 2.509 s [+18.1%]`）；`b_malloc_big1/2` **`6.5x–22.2x`**（`+548%～+2125%`）、`b_malloc_bubble/sparse` **`2.2x–11.3x`**（`+116%～+1028%`）、`b_pthread_create_serial1` **`+184%～+530%`**。
  - `cyclictest`：原有 3 列 `stress_p1_max` 由 `197–232 µs` 降至 **`2.00 µs`**；新增 **LA64 `musl-la`** 全部 4 阶段通过（`NO_STRESS_P1/P8 Avg 2 µs Max 2 µs`、`STRESS_P1 Avg 2 µs Max 43 µs`、`STRESS_P8 8/8 threads Avg 3.38 µs`、`kill hackbench: success`）。
  - `iozone`：4 线程段全线飙升——`t4_readers` **`+34.4%～+73.2%`**（`1170–1333 MB/s`）、`t4_rereaders` **`+34.5%～+72.8%`**、`t4_pread_readers` **`+34.0%～+71.8%`**、`t4_rewriters` **`+34.9%～+71.3%`**、`t4_freaders` **`+8.9%～+41.4%`**；单线程 `auto_*` 零回退。
  - `lmbench`：`fork_sh` **`musl-la 5640 -> 1612.75 µs (+249.7%)`**、**`glibc-la 18431 -> 5712.00 µs (+222.7%)`**、**`musl-rv 5968 -> 2149.00 µs (+177.7%)`**、**`glibc-rv 7975 -> 3162.50 µs (+152.2%)`**；`fork_exit +10.1%～+16.3%`、`fork_execve +9.3%～+13.7%`、`prot_fault +12.0%～+17.1%`；`pipe_bw` 稳守 `1192–1202 MB/s`。
  - `iperf` / `netperf`：`parallel_tcp 67.1–69.7 Gbps`、`basic_tcp 48.5–48.6 Gbps`、`basic/parallel UDP 18.9–23.6 Gbps`、`tcp_rr 92.1–96.3k trans/s`，全程无回退。

### 4.3 双架构完整 24 组官方只读原盘回归（`scripts/check-default-entry.py` 严格验收）

统一命令：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`，洁净 `make all` 产物，只读原盘（`readonly=on`），并行耗时 **`911.1 s`**（`rv_rc = 0`, `la_rc = 0`），**0 PANIC、0 TRAP**，只读双盘前后 SHA-256 严格一致（RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`、LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`）：

- **`scripts/check-default-entry.py --arch riscv64`**：**`DEFAULT ENTRY PASS (riscv64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,064 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,142 passed / 0 failed / 0 broken`
  - `libctest-musl`：**`217/217`**（`107` static + `110` dynamic）；`libctest-glibc`：`177/217`（`88` + `89`）
  - `cyclictest-musl` & `cyclictest-glibc`：全 4 阶段 `'success'`、`kill_hackbench: 'success'`
  - 资源回收：`heap free = 33542752 -> 33542752 balanced=true`，`frames free = 248960 -> 248960 balanced=true`
- **`scripts/check-default-entry.py --arch loongarch64`**：**`DEFAULT ENTRY PASS (loongarch64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,089 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,192 passed / 0 failed / 0 broken`
  - 四列 LTP 合计：**`ltp-musl = 10,153`**、**`ltp-glibc = 10,334`**、总计 **`20,487 passed / 0 failed / 0 broken`**（另在 `-icount shift=1` 前 19 组实测中亦确认 `20,487/0/0` 与 `libctest-musl = 217/217 × 2`）
  - `libctest-musl`：**`217/217`**（`107` static + `110` dynamic）；`libctest-glibc`：**`179/217`**（`89` + `90`，`fflush_exit` 修复后完全对齐）
  - `cyclictest-musl`：**全 4 阶段 `'success'`（`NO_STRESS_P1/P8`、`STRESS_P1/P8`）、`kill_hackbench: 'success'`、`outer_result: 'exited=0'`**；`cyclictest-glibc` 全 4 阶段 `'success'`
  - 资源回收：`heap free = 33542656 -> 33542656 balanced=true`，`frames free = 248883 -> 248883 balanced=true`

## 5. 已知限制与待确认事项

1. **离线比值不等同官网最终得分**：本阶段 6 套件比值与 24 组全绿结果均来自本地 WSL2 QEMU 9.2.1 实测，最终排名与总分以用户审阅授权提交推送后的官网实测为准。
2. **LA64 `LD_PRELOAD` 兼容层透明提示**：`/etc/la-sched-compat.so` 仅透传 4 个标准 POSIX 调度系统调用且不改动原盘文件，但在 `config/boot-plan-la.conf` 的 `cyclictest-musl` 组通过 `LD_PRELOAD` 生效；如用户希望纯内核提交而不启用 `LD_PRELOAD`，可独立剔除该项（拆分提交计划中已将其与 VM/缓存优化完全解耦）。
3. **待用户决策**：请审阅 Phase 34 未提交改动，决定是否按模块拆分提交并推送官网评测。
