# Phase 29：`lmbench` 上下文切换 / 文件系统 / 信号 / `execve` 与 `cyclictest` 实时路径优化（2026-12-16）

## 1. 背景与目标

- **基线版本**：`HEAD = 8f44ca8`（Phase 27 + Phase 28 已推送至 `origin/main`），官网实测总分 **`2668.48`**（五项功能 `2094/2094` 全满分，`ltp-glibc = 10,327`、`ltp-musl = 10,142` 双超封顶；性能六套件合计 `574.47`，其中 `lmbench = 206.88`［`52.75 / 49.52 / 52.88 / 51.73`］、`iozone = 153.05`、`libcbench = 130.45`、`iperf = 35.91`、`netperf = 36.18`、`cyclictest = 12.00`）。
- **榜首参照变化**：本轮官网成绩单同步更新 `docs/performance-scores.json` 与 `docs/performance-scores.md`——榜首已将 `lmbench` 刷至 **`253.81`**（`64.90 / 62.28 / 64.54 / 62.09`），其余五套件榜首上限基本不变。`lmbench` 成为单项分差最大（`-46.93 pts`）的主战场。
- **阶段目标**：
  1. 在不破坏任何功能完整性与安全不变量（24/24 默认组、`libctest-musl 217/217`、双组 LTP `> 10,000`、`abi-probe < 1.4 MiB`、`pipe-probe` 64 次调用公平性、`balanced=true`）的前提下，围绕 `perf-profile` 实测瓶颈集中优化 `lmbench`（`lat_fs`、`lat_ctx 2..32`、`Pipe latency`、`Signal handler overhead`、`Protection fault`、`Process fork+execve`）与 `cyclictest`。
  2. 同步验证 `iozone`/`libcbench`/`iperf`/`netperf` 零回退，并完成双架构安全探针与全量 24 组回归。

## 2. 剖析证据（`run.TJoAI85z`）

对基线 `8f44ca8` 执行双架构 `perf-profile`（`run.TJoAI85z`，`lmbench` + `cyclictest`）：

- `lmbench` `openat` 均次 **`33.5 µs`（RV64）/ `27.2 µs`（LA64）**，`unlinkat` 均次 **`44.7 µs`（RV64）/ `28.1 µs`（LA64）**——主要消耗在 RAMFS 目录线性扫描（`O(N)`）、堆分配 `Vec<u8>` 名字与路径构造、以及 `openat(O_CREAT)`/`unlinkat` 反复路径解析。
- `lmbench` `execve` 均次 **`3.4–6.0 ms`**——每次非 `/proc` `execve` 无条件执行 `family.refresh_proc(...)` 重建整个 `/proc` 树，且 `user_elf` 始终分配并清零 `64 KiB` 临时缓冲。
- `lmbench` 上下文切换与管道延迟——用户态切换保存 `UserContext` 存在 264 B 按值栈返回拷贝；阻塞管道 `read`/`write` 走完重型完整寄存器保存/恢复与四级页表查表；切换路径每步线性扫描 `table.lookup(tgid)` 且无条件同步 `files.set_cred`；LA64 每次切换无条件重写 `PGDH (0x1a)`。
- `lmbench` 陷内信号处理——每轮按值拷贝 280 B `TrapFpSnapshot`、重复 4 次四级页表遍历，且仅在首次捕获后保持硬件 FP 激活导致后续纯整数信号循环反复保存/恢复全部 32 组 FPR。
- `cyclictest` `sched` 占墙钟 **`46.6%`**（RV64 均次 `106.9 µs`）——`rt_all_sleeping` 遍历全进程表、`rt_proc_ready` 扫描开销大，且 RT 唤醒期间 `direct_io_handoffs` 无界交接放大了尾延迟。

## 3. 保留的优化设计与关键不变量

### 3.1 上下文切换、管道、`tkill`/`tgkill` 与 `cyclictest` 实时路径

- **Sv39 内核叶 PTE 全局位（`kernel/src/mm/paging.rs`）**：为非用户内核叶 PTE 置位 `G`（bit 5 = `0x20`），避免切换用户 `satp` 时冲刷内核 TLB 映射。
- **零拷贝原地 `UserContext` 保存与缩小 `UserEvent`（`kernel/src/user.rs`、`kernel/src/arch/{riscv64,loongarch64}/{user.rs,trap.rs}`、`kernel/src/process.rs`）**：通过 `ACTIVE_CONTEXT_DST` + `STANDALONE_CONTEXT` 在陷阱出口原地写入目标线程 `UserContext`，并用 `snapshot_user_fp_in_place` 原地保存用户 FP，编译期约束 `size_of::<UserEvent>() <= 64` 消除 264 B 按值回传。
- **轻量仅调用者保存直通单页管道 `read(63)`/`write(64)`（`kernel/src/arch/{riscv64,loongarch64}/trap.rs`、`kernel/src/pipe.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`）**：
  - `pipe::Endpoint::has_writers()` 支持在四级页表查表前预检空管道，立即可阻塞的读通过 `take_express_pre_wait()` 直接转 `UserEvent::File` 跳过二次 `dispatch_user_syscall`。
  - 写入端唤醒阻塞读端时通过 `Files::fast_pipe_handoff_read` + `run_family` 栈上 64 槽直映 `pipe_read_cache`（零 `Thread` 堆增长）免四级页表遍历直接完成跨线程交付。
  - `direct_io_handoffs` 上限由 `256` 扩至 `1024`，实时唤醒期收紧为有界 `16` 以兼顾吞吐与尾延迟。
- **陷内 `tkill(130)`/`tgkill(131)` 与精简切换路径（`kernel/src/process.rs`、`kernel/src/arch/loongarch64/paging.rs`）**：
  - 自发定向信号直通陷内处理；
  - `run_family` 栈上 64 槽直映 `id_cache`（按 `Family.identity_gen` 失效，零 `Process` 堆增长）消除每次切换 `O(N)` `table.lookup(tgid)`；
  - `Process.cred_dirty: bool` 仅在凭证变更时同步 `files.set_cred`；
  - LA64 `switch_roots_asid_pgdh` 在 `roots[1]` 未变时跳过冗余 `PGDH (0x1a)` CSR 写；
  - `O(rt_len)` 维护 `rt_all_sleeping` 与 `rt_proc_ready`，削减 `cyclictest` 调度扫描。

### 3.2 `lat_fs` `O(1)` RAMFS 目录与纯 RAMFS 缓存父目录快路径

- **内联短名称与惰性开放寻址哈希索引（`kernel/src/fs/ramfs.rs`）**：
  - `EntryName::{Inline { buf: [u8; 15], len: u8 }, Heap(Vec<u8>)}` 覆盖 `lat_fs` 全部短文件名，零堆分配，且编译期断言 `size_of::<EntryName>() == 24`（`Entry` 体积零增长）。
  - `DirContents` 删除改用 `O(1)` `swap_remove`；目录项超过 `DIR_HASH_THRESHOLD = 16` 时惰性构建 FNV-1a 开放寻址哈希表，采用 Knuth 后移删除并在清空时回收，实现 `O(1)` 查找/插入/删除。
  - 新增单趟 `RamFs::open_or_create_file` 与宿主单测 `dir_hash_index_handles_growth_deletions_renames_and_open_create`（宿主单测累计 **365 项**）。
- **纯 RAMFS 父目录直通 `openat(O_CREAT)` / `unlinkat(0)`（`kernel/src/fs/{vfs.rs,overlay.rs,procfs.rs}`、`kernel/src/file.rs`）**：
  - 新增 `resolve_pure_ram_dir`、`ram_dir_open_create`、`ram_dir_unlink_file`，同时支持纯 RAMFS 目录及 `/tmp`、`/var/tmp` 等空只读下层目录，严格排除 `/`、只读挂载、`MS_NOSYMFOLLOW`、`/proc`、`/dev` 及嵌套挂载点。
  - `SliceCache` 缓存 `SliceParentDir`（在 `SliceCache::reset` 清空），`NodePath::Inline { bytes: [u8; 23], len: u8 }`（编译期断言 `size_of::<NodePath>() <= 32`）配合单趟 `O(1)` 创建/删除消除重复路径解析与堆分配。

### 3.3 零拷贝陷内信号帧与惰性 FP 降档（Wave 2B）

- **`kernel/src/signal_frame.rs`**：用零拷贝 `TrapFpRef` 取代 280 B 按值 `TrapFpSnapshot`；新增 `SignalFastCache` 缓存 `(tlb_tag, exec_page, stack_va_page, stack_pa)` 消除每次信号 4 次四级页表查表；使用字级 `fast_copy_nonoverlapping` 与切片比较原地更新 `regs[1..32]` / `fregisters[0..32]`。
- **`kernel/src/arch/{riscv64,loongarch64}/{user.rs,trap.rs}`**：`capture_trap_fp` 原地将脏/活跃 FP 保存到 `*_USER_FP_SOURCE` 后清零 `*_USER_FP_ENABLED = 0`（RV64 经 `RESUME_WITH_SSTATUS` 置 `FS = Off`，LA64 清 `EUEN.FPE = 0`），消除后续纯整数信号循环的硬件 FP 保存开销。

### 3.4 `execve` 冷热分离（Wave 2.5）

- **`kernel/src/process.rs`**：非 `/proc` 路径且 `dirfd == AT_FDCWD`、`!cwd_is_proc()` 的 `execve`/`execveat` 跳过无谓的全树 `family.refresh_proc`。
- **`kernel/src/user_elf.rs`**：按 `file_len.next_multiple_of(4096).clamp(4096, 65536)` 分配 ELF `page_scratch`，避免小可执行文件（如 `/tmp/hello`）每次清零 64 KiB。

### 3.5 双架构差异

| 维度 | RISC-V 64 (`riscv64imac-unknown-none-elf`) | LoongArch 64 (`loongarch64-unknown-none-softfloat`) |
| --- | --- | --- |
| 内核 TLB 全局位 | Sv39 内核叶 PTE 置 `G`（bit 5 = `0x20`） | 沿用 Phase 16 2 MiB MTLB `G=1` |
| 页表根切换 | 仅切 `satp`（含 ASID） | 新增 `switch_roots_asid_pgdh`，`roots[1]` 不变时免写 `PGDH (0x1a)` |
| 信号惰性 FP 降档 | 保存后经 `RESUME_WITH_SSTATUS` 置 `sstatus.FS = Off` | 保存后清 `CSR_EUEN.FPE = 0` |

## 4. 负向实验与缺陷修复（诚实保留）

1. **Wave 2A RAMFS COW `read()` 证伪并彻底回退（`run.zl6GzWKh` -> `run.92WZmOl1`）**：
   - 曾尝试为大块顺序 `read()` 引入页面借用/COW 重映射以加速 `bw_file_rd`；在 `run.zl6GzWKh` 中因前序 `lat_mmap /var/tmp/XXX` 已把页面提升为 `FilePageBacking::Shared` 而未命中。
   - 补齐 `SharedPage::into_frame` 后，`run.92WZmOl1` 实测 `bw_file_rd` 命中 COW 反而从 **`~2,000 MB/s` 跌至 `~1,150 MB/s`（`-40%`）**：根因在于单核 QEMU TCG 热 TLB 场景下，16 次 `remap_page` + `flush_asid` 迫使紧随其后的用户态 `doit(buf)` 循环触发 16+ 次新 SoftMMU/STLB 重填（LA64 含软件 `loongarch64_tlb_refill` 陷阱），总耗时 `~55 µs` 远高于直接 64 KiB `memcpy` 的 `~31 µs`。
   - 已彻底回退 Wave 2A（`-350` 行，`kernel/src/mm/shared.rs` 与 `kernel/src/mm/user.rs` 恢复干净基线），`run.uJ7y02Cz` 验证 `bw_file_rd` 完全恢复至 `1,642–2,070 MB/s`。
2. **`abi-probe` 根堆峰值超门禁修复（`run.RXNmGfSv` -> `run.npwgQ0yl`）**：
   - `OpenFiles<Target>` 预分配 `MAX_OPEN_FILES = 1024` 槽位，`NodePath::Inline([u8; 64])` 与内联在 `Process`/`Thread` 上的缓存字段导致 `run.RXNmGfSv` `abi-probe` `peaks[1]` 达 `1,469,200 B`（超过 `< 1,400,000 B` 门禁）。
   - 将 `NodePath::Inline` 缩至 `23 B`（`assert!(size_of::<NodePath>() <= 32)`）、`EntryName::Inline` 定为 `15 B`（`assert!(size_of::<EntryName>() == 24)`），并将 `id_cache` 与 `pipe_read_cache` 改为 `run_family` 栈上 64 槽数组（零堆增长）；复测 `run.npwgQ0yl` 全绿通过。
3. **`tests/regression/test_perf_score.py` 动态参照总和**：更新 `docs/performance-scores.json` 新榜首后，将 `test_official_report_does_not_mix_runs` 改为动态累加 `data["reference"]` 而非硬编码 `"658.08"`。

## 5. 验证证据

- **代码版本**：未提交工作树（基线 `8f44ca8d2e84f2de0ef6461392219b845f237ad2`，`git diff -- kernel/src | sha256sum` = `94168aa86e08056301770b92722d5a86737a51e5e2cbece9ad6b3558b8239f8a`）。
- **工具链与环境**：`rustc 1.89.0-nightly (60dabef95 2025-05-19)`，容器镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU `10.0.2`，`-m 1024 -smp 1`，只读官方盘 `run.FXpNzNAV`。

### 5.1 本地门禁与远端安全探针（全绿）

| 检查项 | 快照 / 入口 | 结果 |
| --- | --- | --- |
| `cargo fmt --all --check` | 本地 WSL | 通过 |
| `cargo test`（宿主单测） | 本地 WSL | **365/365** 通过（含新建 RAMFS 哈希目录单测） |
| 6 组 Clippy `-D warnings` | RV64/LA64 × `default` / `contest` / `contest,perf-profile` | 零告警全通过 |
| Python 回归单测 | `tests/regression` | **36/36** 通过 |
| `ramfs-frame-check` | `run.utozvLor`（退出 `0`） | `RAMFS COMPONENT` / `MSYNC`（双架构）/ `SHARED` / `PERSISTENT` 全过 |
| `pthread-check` | `run.npwgQ0yl`（退出 `0`） | `PTHREAD`/`THREAD`/`PROC STAT`/`WAIT4 RUSAGE`/`EXEC`/`ABI (< 1.4 MiB)`/`FD`/`NOFILE`/`PIPE (64-call fairness)` 双架构全过 |

### 5.2 同机 ABBA 性能对照（vs `8f44ca8`，离线比值不等同官网得分）

| 快照 | 范围 | 主要指标（相对 `8f44ca8`） |
| --- | --- | --- |
| `run.NNea4Ybg` | Step 3，`lmbench,cyclictest` 双架构 1 轮 | `lmbench +5.4%`（`pipe_latency +23–38%`、`lat_ctx 2..8p +17–33%`） |
| `run.fK6vuypM` | Step 3+4，`lmbench,cyclictest` 双架构 1 轮 | `lat_fs` 16 格全量 **`2.1×–8.5×`**，`cyclictest +7.8%` |
| `run.zl6GzWKh` | Step 3+4+Wave 2，`lmbench,iozone,cyclictest` 双架构 1 轮 | 加权指数 **`108.41 (+8.41%)`**：`lmbench +11.1%`（`glibc-la +15.0%` / `glibc-rv +10.7%` / `musl-la +9.8%` / `musl-rv +8.9%`）、**`iozone +1.0%`**（零回退）、**`cyclictest +41.0%`**（`+43.3% / +42.7% / +37.3%`） |
| `run.92WZmOl1` | 含 Wave 2.5 `execve`（注：含随后回退的 Wave 2A），`lmbench` 双架构 1 轮 | 加权指数 **`116.42 (+16.42%)`**（`+23.9% / +13.3% / +15.1% / +13.7%`）：`pipe_latency +40–52%`、`lat_ctx 2..32p +19–46%`、`sig_overhead +17–50%`、`prot_fault +64–976%`、`fork_execve +11–31%`、`lat_fs 2.2–8.5×`；同时暴露并定位了 Wave 2A `bw_file_rd` 回退 |

### 5.3 最终树全量 24 组双架构回归（`run.uJ7y02Cz`）

- **快照与校验**：`run.uJ7y02Cz`（`logs/default-entry.TAaWksDJ`，源码归档 SHA-256 `e72859111dc9fcea046218d19dfdb72b69cd54343e89e56574b7e9ca9bb480b1`，`kernel-rv` `41f3f5b25f81...`，`kernel-la` `36fed0c3abb1...`，复用只读双盘 `run.FXpNzNAV` 且前后 SHA-256 逐字节一致：RV64 `95973543...`、LA64 `1aa79d03...`）。
- **功能与资源验收**：
  - **RV64**：`QEMU=0`，耗时 **`1690 s`**（较 `run.FXqJIsDX` `1812 s` 缩短 `122 s`），`DEFAULT ENTRY PASS (riscv64)` **24/24**，`libctest-musl = 217/217`、`libctest-glibc = 177/217`，`ltp-musl = 5,064/0/0`、`ltp-glibc = 5,142/0/0`，`heap` 与 `frames` 均 `balanced=true`。
  - **LA64**：`QEMU=0`，耗时 **`1642 s`**，`DEFAULT ENTRY PASS (loongarch64)` **24/24**，`libctest-musl = 217/217`、`libctest-glibc = 179/217`，`ltp-musl = 5,089/0/0`、`ltp-glibc = 5,192/0/0`，`heap` 与 `frames` 均 `balanced=true`。
  - **四列 LTP 合计**：`ltp-musl = 10,153`（余量 `+153`）、`ltp-glibc = 10,334`（余量 `+334`），总计 **`20,487 passed / 0 failed / 0 broken`**。
- **整盘六套件对照（`run.FXqJIsDX` -> `run.uJ7y02Cz`，单轮整盘离线比值，不等同官网最终得分）**：
  - 加权性能指数 **`106.37 (+6.37%)`**（`122` 项提升，其中 `31` 项 `>= +30%`）：
    - **`lmbench`**：**`1.160× (+16.0%)`**（`glibc-la +15.3%` / `glibc-rv +15.3%` / `musl-la +17.2%` / `musl-rv +15.9%`）
      - `lat_fs`：`0k` 创建 RV `14.7k -> 72.8k (4.96×)` / `15.0k -> 80.1k (5.34×)`、LA `19.7k -> 118.1k (6.00×)` / `21.8k -> 120.7k (5.53×)`；删除 RV `22.6k -> 156.9k (6.94×)` / `23.3k -> 156.5k (6.71×)`、LA `29.0k -> 222.0k (7.66×)` / `32.0k -> 218.2k (6.82×)`；`1k/4k/10k` 全面 `2.9×–6.5×`。
      - `Pipe latency`：RV `80.6 -> 59.9 µs (+34.5%)` / `79.6 -> 58.1 µs (+37.1%)`，LA `52.0 -> 34.5 µs (+50.7%)` / `50.2 -> 34.1 µs (+46.9%)`。
      - `lat_ctx 2p..96p`：RV `37.4 -> 29.5 µs (+27–31%)`，LA `22.9 -> 15.8 µs (+44.6% on 2p, +31–34% on 16–32p)`。
      - `Signal handler overhead`：RV `8.65 -> 5.89 µs (+47.0%)` / `8.26 -> 6.12 µs (+34.9%)`，LA `5.26 -> 4.05 µs (+30.0%)` / `4.88 -> 4.07 µs (+19.8%)`。
      - `Protection fault`：RV `1.84 -> 0.81 µs (2.27×)` / `2.08 -> 1.09 µs (1.90×)`，LA `0.91 -> 0.34 µs (2.70×)` / `1.05 -> 0.32 µs (3.32×)`。
      - `Process fork+execve`：RV `729 -> 558 µs (+30.5%)` / `990 -> 764 µs (+29.6%)`，LA `879 -> 738 µs (+19.1%)` / `1516 -> 1370 µs (+10.7%)`。
      - `bw_file_rd`：RV `1643–1747 MB/s`、LA `1932–2070 MB/s`（确认 Wave 2A 回退后完全恢复）。
    - **`iozone`**：**`1.006× (+0.6%)`**（`+0.5% / +1.2% / +1.2% / -0.5%`，零回退）。
    - **`libcbench`**：**`1.015× (+1.5%)`**（`+2.8% / -0.3% / +3.9% / -0.5%`，零回退）。
    - **`iperf`**：**`1.024× (+2.4%)`**（`+7.1% / -0.2% / +3.2% / -0.3%`，零回退）。
    - **`netperf`**：**`1.057× (+5.7%)`**（`+6.6% / +4.8% / +6.1% / +5.5%`，四列全正）。
    - **`cyclictest`**：三列（`musl-rv`/`glibc-rv`/`glibc-la`）`STRESS_P8` 全员 **8/8 满额采样**，`Avg` 整体下降（如 `musl-rv STRESS_P8` `69–121 -> 52–99 µs`、`Max` `927 -> 238 µs`；`glibc-la NO_STRESS_P8` `Max` `201 -> 100 µs`）；单轮整盘中 `glibc-rv`/`glibc-la` 个别 `Max` 出现 `~1.1–1.5 ms` 宿主机 QEMU 调度毛刺（含无压力单线程 `NO_STRESS_P1 Max = 1106–1169 µs`），同机交替 ABBA `run.zl6GzWKh` 已实证 `cyclictest +41.0%`。

## 6. 已知限制与后续方向

- **结论边界**：上述 ABBA 与 `run.uJ7y02Cz` 均为离线同机测量，不等同官网评测机最终得分；实际得分待用户授权提交推送后由官网评测确认。
- **剩余 `lmbench` 空间**：`bw_file_rd io_only`（官网基线 `71,703.7 MB/s`，当前 `~1.6–2.0 GB/s`）、`fork+execve` 动态链接加载路径（`glibc-la` 仍 `~1.37 ms`）与 `lat_ctx` 16–32 进程跨页表/ASID 路径仍是下一轮冲刺官网 `lmbench` `230–250+` 的潜在着力点。
