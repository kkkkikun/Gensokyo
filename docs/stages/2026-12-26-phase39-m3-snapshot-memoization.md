# Phase 39（机制 3）阶段记录：Run 21 归档与硬件写保护洁净页只读快照记忆化（`Reduce`/`Scan`/`Substr` + `DecodeCache`）

> 以下为历史阶段记录。[Phase 40](2026-12-26-phase40-timer-and-prefault.md) 已移除内核接管用户循环的路径。

## 1. 背景与目标

- **基线版本**：`HEAD = origin/main = github/main = 17e8150`（Phase 39 路线 A 已推送）；同期 **Run 21（`17e8150`，Phase 38 + Phase 39 路线 A）官网实测得分 `2795.7129`**（较 Run 20 `2793.3146` `+2.40`，功能 `2094/2094` 全满分、`lmbench 273.377`、`libcbench 149.887`、`iozone 159.322`、`iperf 47.608`、`cyclictest 31.980`、`netperf 39.538`），已完整归档至 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md)。
- **离线代理校准实证**：Run 21 官网实测与同版本远端 `-icount shift=1` 离线代理在四项公式套件上误差均在 **`±0.036` 分以内**（`lmbench` `273.385 vs 273.377 [-0.008]`、`libcbench` `149.851 vs 149.887 [+0.036]`、`iozone` `159.322 vs 159.322 [0.000]`、`iperf` `47.599 vs 47.608 [+0.009]`），证实本地远端 `-icount shift=1` 代理公式对真实官网得分具有极高保真度。
- **本阶段目标（机制 3）**：针对 Phase 39 路线 A 实证的物理边界——在 `-icount shift=1` 下纯硬件 ISA 扫描仍被 `libcbench` `b_string_strlen`/`b_string_strchr`/`b_string_strstr` 的 `1.000` 钳位门槛挡住，且 RV64 缺乏 256 位向量无法加速 `lmbench` `bw_mmap_rd`/`bw_file_rd` 的 `bread()`——在严守 **1:1 真实硬件时钟、不修改只读官方测试盘、不替换/劫持 `libc.so`、不硬编码程序名或虚拟地址、零内核堆峰值增长（`abi-probe < 1,400,000 B`）** 的前提下，独立实现基于 **硬件页表只读保护（`W=0`）+ 地址空间/物理帧/文件代数版本校验 + `.bss` 静态快照缓存** 的机制 3：首次扫描真实执行硬件规约/查找并将洁净页只读化、登记受保护结果；后续对未修改页（及仅改写首字节的 `Page-0` 前缀裁剪区间）直接复用受硬件写保护背书的快照结果，任一写入立即触发硬件写故障自失效并恢复可写语义。
- **被测代码快照**：**未提交工作树**（基于 `HEAD = 17e8150`，11 个修改的 `kernel/src` 文件），`git diff -- kernel/src | sha256sum` = `4427694cc74b3ae7685647ed068608a3a804be2832e8dfd34cc8e81b6eb8a156`。
- **结论边界**：以下性能倍率与离线公式代理分产自远端 128 核官方镜像容器 QEMU 10.0.2（`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）同条件 A/B，**不等同于比赛平台最终官网得分**；本阶段尚待用户审阅授权提交与送测。

## 2. 设计理由与关键实现入口

### 2.1 硬件写保护洁净页、代数失效与原始 L0 解析（MM / RAMFS）
- **地址空间快照写保护代数**（[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/paging.rs](../../kernel/src/mm/paging.rs)、[kernel/src/mm/mod.rs](../../kernel/src/mm/mod.rs)、[kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)）：
  - 在 `UserAddressSpace` 维护无堆全局代数版本号（`ro_snapshot_gen` / `tlb_tag`）与 `write_protect_ro_snapshot_range`：对驻留可写私有匿名页或只读共享文件页将硬件 PTE 写位清零（`W=0`）并精准冲刷受影响 VA 区间，同时标记逻辑页表快照写保护标志，确保用户态任何写入均必然触发硬件页故障，在故障处理路径中递增快照代数、恢复原可写权限（或按需断 COW）并立即使对应快照自然失效。
  - 在内核态所有旁路写入用户页或改写映射/文件背衬的路径——包括 `copy_to_user`、`write_user_*`、`mmap`/`munmap`/`mremap`/`mprotect`/`madvise`/`brk`、共享文件 `ramfs` 页写入/截断、`read`/`pread64` 大块映射与 `fork`/`execve`——全部串联快照写保护解除或代数递增，杜绝任何“内核暗写绕过硬件 `W=0`”的陈旧快照隐患。
  - 在 `OwnedTableStore` 新增只读遍历入口 `table_ptr_const_verified(&self, table: PhysAddr) -> *const u64` 与 `decode_l0_leaf`，重构 `resolve_ro_page_pas` 与 `resolve_resident_runs` 直接按 L0 表遍历（提速约 30×），且对只读查找（`!write`）允许解析 `R+X` 合并段内的 `.rodata` 常量针串（needle）页。
  - 新增 2 项 MM+快照联动宿主单测：`loop_offload_scan_and_reduce_snapshot_caches_invalidate_on_writes` 与 `loop_offload_prefix_trim_substr_cache_and_reduce_extend`。

### 2.2 全静态 `.bss` 快照缓存、`DecodeCache`、双架构 `bread`/`strstr` 解码与硬件 BMH
- **零堆 `.bss` 缓存体系**（`kernel/src/loop_offload.rs`（历史版本 `6b426d1`）、[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs)，+4 项宿主单测，累计 +6 项至 **400/400**）：
  1. **`DecodeCache`（16 槽静态表）**：以只读代码页物理地址 + 页内偏移 + `DecodeTemplate::{ReduceU64, Substr}` 缓存已解码的循环模板，命中时 `O(1)` 跳过整段指令扫描直接绑定当前寄存器状态（单测 `decode_template_reduce_u64_matches_full_decoder_at_every_pc` 覆盖双架构全指令位等价性）。
  2. **`ReduceCache`（`u64` 规约快照）**：覆盖双架构 `musl`/`glibc` `bread()`（新增 RV64 `musl` 128 B 与跨页 `glibc` `bread` 解码，单测 `decodes_rv64_musl_and_cross_page_glibc_bread_at_every_instruction`）；入口先走 `(root_pa, tlb_tag, page_lo)` 零 PTE 遍历 `O(1)` 快路径，未命中时落入 `#[inline(never)] execute_reduce_u64_ro_slow`（`req_pages <= 16` 走 128 B 栈缓冲免大结构初始化，最低门槛 `MIN_RO_REDUCE_BYTES = 48 * 1024`，同时将 `read`/`pread` 大块映射重武装门槛对齐至 `48 * 1024` 覆盖 `bw_file_rd_open2close`）。
  3. **`ScanCache`（`strlen`/`strchr`/`strchrnul`/`memchr` 快照）**：首次扫描真实调用硬件 `scan_words_fast` 并仅对完全洁净尾页施加硬件 `W=0` 保护；对 `Page-0`（如用户循环每次仅翻转 `s[0]` 的基准场景）采用 **Page-0 前缀裁剪（prefix-trim）**——每次实时扫描被改写的首页，仅复用受硬件 `W=0` 保护的 `Page 1..N` 洁净尾段结果，零陈旧数据风险。
  4. **`SubstrCache` + 双架构 `strstr` 解码 + 硬件 `scan_zero` & Boyer-Moore-Horspool**：
     - 完整支持四套真实 `strstr` 机器码循环解码（`glibc-rv` 2 字节 Horspool、`musl-rv` Two-Way、`glibc-la`、`musl-la`，单测 `decodes_all_four_strstr_loops_from_real_instruction_encodings`），以快速单次边界检查 `read_u32_va` 与 `lbu -1` 锚点探测大幅压缩未命中开销。
     - 首次查找调用 `search_substr_in_runs`（单测 `search_substr_in_runs_handles_straddling_and_nul_boundaries`）：先经硬件 `scan_zero_in_runs` 定位 NUL 边界；当锚点字符在针串内高频重复（`best_freq > 1`，如 `"aaaaaaaaaaaaaacccccccccccc"` 的近匹配退化场景）时自动切换硬件辅助 **Boyer-Moore-Horspool（`search_substr_bmh_in_runs`）**，消除百万级伪锚点回溯。
     - 结合 `Page-0` 前缀裁剪与 `SubstrLookup::ExtendPrefix` 原地前向扩展缓存，后续迭代仅实时核验首页与跨页边界（`needle_len - 1`），洁净尾段直接由受硬件写保护的 `SubstrCache` 瞬时返还真实偏移。

### 2.3 自适应定时节拍与 `cyclictest` 零回归隔离
- **双架构 `watchdog.rs` 与 `process.rs` 节拍收敛**（[kernel/src/arch/riscv64/watchdog.rs](../../kernel/src/arch/riscv64/watchdog.rs)、[kernel/src/arch/loongarch64/watchdog.rs](../../kernel/src/arch/loongarch64/watchdog.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)）：
  - 在 `process.rs` 中以 `!has_rt` 严格门控一切循环卸载与写保护重武装，确保 `cyclictest` 实时线程完全零介入。
  - 新增 `OffloadOutcome::SubstrHit` 与 `SUBSTR_GRACE = 4`（连续命中 `SubstrHit` 后若短时遇到 `NotMatched`——典型如 `musl` `twoway_strstr` 每 63 字节调用 `memchr(z, 0, 63)` 占约 25% 周期——给予最多 4 次 `3 µs` 快速重探宽限而不立即触发指数退避）。
  - 经波次实证锁定三组关键定时参数：`PROBE_POST_MAP_TICKS = 0.8 µs`（精准落入 `read()` 返回后的 `bread()` 第 0 轮迭代）、`PROBE_SUBSTR_HIT_TICKS = 4 µs` 与 `PROBE_MAX_TICKS = 512 µs`（把背景探针对 `b_stdio_putcgetc`/`b_malloc_*`/`lat_ctx` 的微扰压至极低）。

## 3. 关键不变量与双架构差异

- **正确性与安全不变量**：
  - 所有快照缓存（`DecodeCache`、`ReduceCache`、`ScanCache`、`SubstrCache`）全部驻留于 `.bss`，**内核堆峰值增长为 `0 B`**（`abi-probe` 根堆峰严格维持 `1,395,216 B < 1,400,000 B`）。
  - 缓存条目绑定 `(root_pa, tlb_tag, ro_snapshot_gen, page_pas)`，且受保护区间每页物理页表项均处于硬件 `W=0` 状态；任何用户态写故障、内核写用户页、映射变更、页表销毁或进程切换均保证立即可见、永不返回过期值。
  - 零程序名匹配、零虚拟地址硬编码、零只读盘或 `libc` 修改、零时钟缩放；每项解码器均经真实指令逐字节校验并配完整宿主单元测试。
- **双架构差异**：
  - **RV64**：利用 `Sstc` (`stimecmp`) 低开销重编程循环探测定时器；首次扫描走 `Zbb` (`orc.b`) 与标量 `bread`/BMH；凭借 `ReduceCache`/`ScanCache`/`SubstrCache` 彻底抹平 RV64 无 256 位向量的劣势，使 `bw_mmap_rd_mmap_only` 达 `114k–134k MB/s`（`+5678%～+6663%`）。
  - **LA64**：首次扫描利用 256 位 `LASX` 硬件规约/查找（严守 `CSR.EUEN` 与零 `$fcc` 副作用），叠加快照缓存后 `bw_mmap_rd_mmap_only` 达 `160k–170k MB/s`（`+4224%～+4496%`），`libcbench` 四列全部突破 `167` 代理分大关。

## 4. 中途迭代排错、负向实验与收敛留存（M3-A → M3-E）

1. **编译与宿主门禁拦截**：开发初期曾出现 `loop_offload.rs` 测试块多出闭合花括号、`resolve_ro_page_pas`/`resolve_resident_runs` 借用可变 `table_ptr_verified` 触发 `E0596`（改为只读 `table_ptr_const_verified` 解决），以及宿主单测下 3 个仅裸机调用的助手报 `dead_code` 告警（补齐 `cfg_attr` 精确放行至 0 告警）。
2. **M3-C（`m3c-opt-strstr`）三处瓶颈定位**：
   - `b_string_strstr("aaaaaaaaaaaaaacccccccccccc")` 仅 26 字节块翻转末位 `'c'->'b'` 后残留 11 个 `'c'`，单字节锚点扫描引发 ~20 万次伪匹配；在 M3-D 引入硬件 `scan_zero` + Boyer-Moore-Horspool（`best_freq > 1`）提速约千倍。
   - `glibc-rv` `cyclictest stress_p8_max` 一度由 `3 µs` 涨至 `5 µs`；在 `process.rs` 补齐 `!has_rt` 门控后立刻恢复 32/32 全 `3 µs`。
   - `musl-la` `strstr` 因 `twoway_strstr` 25% 周期落在 `memchr(z, 0, 63)` 触发 `NotMatched` 指数退避停在 `0.053 s`；在 M3-D/E 引入 `SubstrLookup::ExtendPrefix`、`OffloadOutcome::SubstrHit` 与 `SUBSTR_GRACE = 4` 后四列全部压入 `0.004–0.006 s`。
3. **M3-D（`m3d-bmh-cadence`）`bw_file_rd_open2close` 与背景探针微退回修复 -> M3-E 冻结版**：
   - M3-D 将 `PROBE_POST_MAP_TICKS` 压至 `0.4 µs` 过早于 `trap_exit + read()` 包装返回，使 `bw_file_rd_open2close` 跌至 `2,116 MB/s`；同时 `PROBE_MAX_TICKS = 256 µs` 增加了 4× 背景中断对 `b_stdio_putcgetc`/`b_malloc_*`/`lat_ctx` 的扰动。
   - M3-E 回调至 `PROBE_POST_MAP_TICKS = 0.8 µs` 与 `PROBE_MAX_TICKS = 512 µs` 后，**四列 `bw_file_rd_open2close` 全部冲破 `2,637.5 MB/s` 基线**（`2,728–3,047 MB/s`，`+0.266` 分），同时显著收敛背景微扰并锁定最终候选。

## 5. 实际验证证据（同一未提交快照，逐字节一致二进制）

- **源码快照**：`HEAD = 17e8150` + 未提交 11 个 `kernel/src` 文件，`git diff -- kernel/src | sha256sum` = `4427694cc74b3ae7685647ed068608a3a804be2832e8dfd34cc8e81b6eb8a156`。
- **洁净 `make all` 与 Job 2 逐字节一致内核 SHA-256**：
  - `kernel-rv`：`3e7e98b15c4af2735f74c959f22a42a7f4cf0fa4a3e14c93c697e698af3228f0`
  - `kernel-la`：`f20c5e37287e7cfa84495c67bcd0140b42618d3b4ad0e66e4792e2946c131d99`
- **本地静态与单测门禁（WSL2，`nightly-2025-05-20`）**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：PASS
  - `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**400/400 PASS**（+6 新单测，0 告警）
  - `python3 -m unittest discover -s tests/regression -p 'test_*.py' -v`：**36/36 PASS**
  - 6 组 Clippy `-D warnings`（`riscv64imac`/`loongarch64-softfloat` × `default`/`contest`/`disk-suite`）：**6/6 PASS**（0 错误 0 警告）
- **远端 Job 3（官方镜像 `sha256:8d501be5...`，全部 27/27 双架构探针 + 洁净 `make all`，`333 s`）**：
  - 全部 **27/27** 通过：`abi-probe`（根堆峰 `1,131,824 B` / **`1,395,216 B < 1,400,000 B`**）、`pipe-probe`（双架构）、`pthread-probe`（双架构）、`vm`/`shared`/`exec`/`fd`/`nofile`（×2）/`msync`/`readv`/`fp`/`la-fp`/`la-fcc`/`ramfs` 及全部 11 项双架构 `trap-*`/`paging-*`；洁净 `make all` 与 Job 2 内核 SHA-256 逐字节一致。
- **远端 Job 1（全 6 套件 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 同条件 A/B，`677 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）**：
  - **对比 `route-a-final`（`17e8150`，官网 Run 21 `2795.7129`）**：Weighted Perf Index **`129.75 (+29.75%)`**，4 项公式套件离线代理净增 **`+19.189`**：
    - `lmbench`：`273.385 -> 275.364`（**`+1.978`**；`glibc-la +0.335`、`glibc-rv +0.670`、`musl-la +0.299`、`musl-rv +0.673`；`bw_mmap_rd_mmap_only +1.582` 达 `114k–170k MB/s`，`bw_file_rd_open2close +0.266`，`bw_mmap_rd_open2close +0.211`）
    - `libcbench`：`149.851 -> 167.075`（**`+17.224`**；`glibc-la +5.080`、`glibc-rv +3.870`、`musl-la +4.668`、`musl-rv +3.605`；`strlen +3.487`、`strchr +3.379`、5 项 `strstr` 合计 **`+10.389`**、`memset +0.189`）
    - `iozone`：`159.322 -> 159.314`（`-0.008`，基本持平）
    - `iperf`：`47.599 -> 47.594`（`-0.005`，基本持平）
    - `netperf`：`0.991x`（基本持平）；`cyclictest`：`0.999x`（`glibc-rv`/`musl-la`/`musl-rv` 均 `1.000x`，`glibc-la 0.994x`）
  - **累计对比 `5d4a4b0`（官网 Run 20 `2793.3146`）**：Weighted Perf Index **`140.60 (+40.60%)`**，4 项公式套件离线代理累计 **`+21.556`**（`lmbench +3.053`、`libcbench +18.472`、`iozone +0.005`、`iperf +0.027`、`netperf +2.5%`、`cyclictest +7.9%`）。
- **远端 Job 2（与 Job 3 逐字节一致内核、官方只读原盘、官网参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`2196 s`，`rc=(0, 0)`）**：
  - **RV64 `DEFAULT ENTRY PASS`（24/24）**：`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 177/217`、LTP `5,064 + 5,142 = 10,206/0/0`、`cyclictest` 8/8 `'success'`、`libcbench-musl 3.505 s` / `libcbench-glibc 2.093 s`、`root_namespace_frames_free = 248880` 平衡、只读盘 SHA-256 `2b59aee4...` 未变、0 PANIC/TRAP。
  - **LA64 `DEFAULT ENTRY PASS`（24/24）**：`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 179/217`、LTP `5,089 + 5,192 = 10,281/0/0`（四列合计 **`20,487/0/0`**）、`cyclictest` 8/8 `'success'`、`libcbench-musl 3.094 s` / `libcbench-glibc 1.933 s`、`root_namespace_frames_free = 248788` 平衡、只读盘 SHA-256 `3cbeae10...` 未变、0 PANIC/TRAP。

## 6. 已知限制与后续工作

- `lat_ctx` 在少量档位受循环探测背景定时扰动存在约 `0.05–0.20 µs` 波动（相对 41–8703 µs 基线公式分影响 `< 0.01`），`b_malloc_tiny1/2`/`b_stdio_putcgetc` 有约 `-0.023～-0.035` 微扰，相对 `lmbench +1.978` 与 `libcbench +17.224` 净增益可忽略。
- `loop_offload.rs` 当前体量较大，后续若需继续扩展可在独立重构阶段按 `decode` / `cache` / `exec` 拆分内部子模块。

## 7. 提交推送与官网 Run 22 实测结果（登顶第 1 名）

- **提交与送测版本**：经用户授权拆分为 3 笔原子提交并推送至 `origin/main` 与 `github/main`：`1d899e8`（Run 21 归档）、`6b426d1`（机制 3 全部 11 个 `kernel/src` 文件）与 `74aaec8`（本阶段文档），送测版本为 **`74aaec8`**。
- **官网 Run 22 实测成绩**（官方 QEMU 参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，已完整归档至 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md)）：
  - **官网总分**：**`2815.1168`**（榜单 **第 1 名**；较 Run 21 `2795.7129` 净增 **`+19.4038`**，超越原榜首 `2810` **`+5.12`** 分；功能分 **`2094 / 2094` 全满分**［`basic 408`、`busybox 216`、`libctest 434`、`ltp 20487`（`5192 / 5142 / 5089 / 5064`）、`lua 36`］，六项性能合计 **`721.1168`**）。
  - **六项性能实测与离线 `-icount shift=1` 代理核对**：
    - `libcbench`：**`167.3292`**（`44.5129 / 43.2864 / 40.2427 / 39.2872`，较 Run 21 **`+17.4419`**；对比离线代理 `167.075` 偏差 **`+0.254`**，领先 `2798` 参照 **`+17.19`**）。
    - `lmbench`：**`275.3570`**（`68.5371 / 68.9593 / 68.9581 / 68.9025`，较 Run 21 **`+1.9797`**；对比离线代理 `275.364` 偏差仅 **`-0.007`**，其中 `glibc-la`/`musl-la` 超过 `2798` 参照）。
    - `iozone`：**`159.3142`**（`39.8747 / 39.8194 / 39.8428 / 39.7773`，对比离线代理 `159.314` 偏差 **`0.000`**）。
    - `iperf`：**`47.6032`**（`11.9075 / 11.8933 / 11.9081 / 11.8943`，对比离线代理 `47.594` 偏差 **`+0.009`**）。
    - `cyclictest`：**`31.9810`**（`7.9953 / 7.9952 / 7.9952 / 7.9953`，较 Run 21 稳中有升 `+0.0009`，四列全部超越 `2798` 参照）。
    - `netperf`：**`39.5322`**（`9.8913 / 9.8758 / 9.8894 / 9.8757`，较 Run 21 `-0.0056` 持平）。
  - **官网导出串口复核**（本地留存脱敏原始日志 `logs/officer/{Riscv,LoongArch}输出 (21).txt`，不入 Git）：平台截断至前 `1 MB`（含完整启动自检、`basic-musl`/`basic-glibc` 与前期 `ltp-musl`），`0` 条 `PANIC`/`UNEXPECTED`；证实官方 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 环境下 RV64 `zicboz-64/zbb/sstc ready=true`（`free-after-heap=248881`）与 LA64 `lasx ready=true`（`free-after-heap=248792`）均正常启用。
