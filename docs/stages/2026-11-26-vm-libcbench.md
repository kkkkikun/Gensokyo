# 2026-11-26 Phase 2b：可扩展用户虚存、按需栈增长与 `libc-bench` 双架构 `musl` 通关

## 问题与目标

Phase 2a `run.ziTEJ5Wn` 的只读官方盘基线表明：
1. `/musl/libc-bench` 仅能打印前 5 项 `b_malloc_*` 且无 `time:`/`virt:`/`res:`/`dirty:` 行，随后在函数栈包含约 `80 KiB` 局部数组的子项及 `O(P^2)` `shadow_tables()` / 线性页扫描压力下停滞至 `180 s` 超时，`1 MiB` brk 上限与 `2 MiB` 堆引发高达 `548–950` 次 `refused heap requests`。
2. `/glibc/libc-bench` 存在 `unsupported=[78]`（`readlinkat`）及高频堆拒绝，未完成任何 `b_*` 子项即超时；`/proc/self` 与 `/proc/<pid>/smaps` 缺失亦影响 `libc-bench` 内存统计采集。

本阶段目标是在不破坏 `HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f` 既有门禁与 8 组默认官方盘入口的前提下，彻底解决虚存扩展性、按需用户栈增长、`/proc/self/smaps` 与 `SYS_READLINKAT (78)`。

## 设计理由与实现入口

详见 [vm-scaling.md](../design/vm-scaling.md)，主要代码与测试改动：
- 堆与用户虚存扩容及 `O(log P)` 优化：[heap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/heap.rs)（`disk-suite` `8 MiB` 堆）、[mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)（`MAX_HEAP_BYTES = 64 MiB`、惰性 `UserHeap`、`insert_page_sorted`、`mmap_cursor`、`grow_stack_page`、`partition_point` 收缩）、[mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs)（`MAX_MAP_BYTES = 64 MiB`、`MAX_VM_PAGES = 49152`、二分 `owned_page`、跳跃间隙 `find_mapping`、就地页表映射/解除/保护与回滚、保留 `vm_table_budget` 影子检查路径及 3 项新增宿主单测）。
- 双架构按需用户栈陷入：[user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user.rs)（`UserEvent::PageFault`）、[arch/riscv64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/trap.rs)、[arch/loongarch64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs)。
- `readlinkat(78)` 与 `/proc/self/smaps`：[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[fs/procfs.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/procfs.rs)（含 `proc_self_smaps_tracks_current_pid_and_memory_stats` 单测）、[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs)（`Files::readlinkat`）、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)（`PageFault` 续传、`exec_path` 追踪、`refresh_proc` 内存统计）。
- 探针与越界常量对齐：[tests/user/pthread_clone.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/pthread_clone.c)（新增 `128 KiB` 栈按需增长、`3 MiB` `brk` 扩缩、`256` 次 `mmap`/`munmap` 抖动 + `32 MiB` 大映射、`/proc/self/smaps` 与 `SYS_READLINKAT (78)` 核对）、[arch/riscv64/user_probe.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/user_probe.S) 与 [arch/loongarch64/user_probe.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user_probe.S)（将原 `brk-grow` 超限负例字面量从 `0x200000` 调整至 `0x5000000`，以匹配新的 `64 MiB` `MAX_HEAP_BYTES`）。

## 双架构差异

- RV64 与 LA64 在 `trap.rs` 各自按硬件故障寄存器捕获加载/存储缺页并判定 `[STACK_GROW_LOW, USER_VA_END)` 与 `addr >= sp.saturating_sub(4096)`。
- 默认 8 组入口与 `libc-bench` 双架构行为高度一致：`musl` 均完整跑完 27 项子测并 `exited=0`，`glibc` 均推进过 6 项 `b_malloc_*` 并记录 `unsupported=0`；RV64 `/musl/libc-bench` 另捕获 `158` 次 `233`（`madvise`）而 LA64 为 `0` 次（不阻断 `exited=0`）。

## 验证证据与过程留痕

固定环境：`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`（未提交工作树，空暂存区），容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`Restored vendor inputs: 0`。

### 中间失败留痕

1. **`run.hcL8NSC3`（`pthread-check`、`Status: 2`）**：`cargo fmt --all --check` 报格式差异。
2. **`run.iw7bpBTJ`（`pthread-check`、`Status: 2`、归档 `cded6bba...`）**：`user_vm.rs` / `user.rs` 重构初期字段可见性 `data_pages` 私有报错。
3. **`run.hTTUAe9I`（`pthread-check`、`Status: 101`、归档 `a4f59015...`）**：Clippy `-D warnings` 报 `clippy::if_same_then_else`。
4. **`run.T7prl2Dp`（`la-user-check`、`Status: 1`、归档 `1e0acab9...`）**：`brk-grow` 探针 `exit-code=120`；核查为 `MAX_HEAP_BYTES` 提升至 `64 MiB` 后，旧负例 `0x200000` 变为合法映射，已将双架构 `user_probe.S` 超限探测常数字面量同步更新为 `0x5000000`（`80 MiB`）。

### 最终串行通过矩阵

先导运行（`1e0acab997887c7c891058900bea4fcbbe975ace9871d66f44115f01db490bbac`，随后仅改动 `#[cfg(feature = "user-probe")]` 门控下的双架构 `user_probe.S`）：
- **`run.ItP85ggA`（`bash scripts/remote.sh pthread-check`、`Status: 0`）**：`fmt --check`、**326** 宿主单测、双架构默认+`contest` Clippy `-D warnings`、RV64/LA64 `pthread-probe`（含按需栈增长/`brk` 扩缩/256×`mmap`/`smaps`/`readlinkat`）、`thread-probe`、`proc-stat-probe`、`wait-rusage-probe`、`exec-probe`、`abi-probe`、`msync-probe` 与 `make all` 全通过。
- **`run.LY5hYhwh`（`bash scripts/remote.sh vm-probe`、`Status: 0`）**：`bash scripts/vm-probe.sh`（`VM PROBE OK`）与 `make all` 通过。

最终源码归档（`c84237cbb8b7c7c891058900bea4fcbbe975ace9871d66f44115f01db490bbac`）串行四连通过：

| 远端运行 | 命令 | 状态 | 核心实证结果 |
| --- | --- | --- | --- |
| `run.8QPx2jRU` | `bash scripts/remote.sh la-user-check` | `Status: 0` | `fmt --check`、**326** 宿主单测、RV64/LA64 Clippy（含 `user-probe`/`user-elf`）、LA64 `user-probe`（release/debug）+ `nested-trap` + `user-elf` 正反例、RV64 `probe-user.sh`（含 `probe_vm_table_budget` 与新 `0x5000000` `brk-grow`）+ `nested-trap` 与 `make all` 全过 |
| `run.Rsckwm0R` | `bash scripts/remote.sh contest-check` | `Status: 0` | `make check`、双架构 `contest` Clippy 与 [contest-boot.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/contest-boot.sh) 全过（`CONTEST BOOT OK`） |
| `run.UOrNMtOO` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0` | RV64/LA64 全 8 组零回归：Basic 各 **30/32**、LTP 各 **8/8** `113 passed` `unsupported=0`、BusyBox 四组 **53/53**、Lua 四组 **9/9**（`lua-glibc` `unsupported=[0, 0, 0]`、`busybox-glibc` `unsupported=[4, 71, 71]` 已消除 `78`）、86/86 ELF 帧守恒、根命名空间帧（RV64 `259354`、LA64 `259313`）与 `8 MiB` 根堆 `balanced=true` |
| `run.Dp9AHSkB` | `bash scripts/remote.sh libcbench-baseline run.OUXVQt2c` | `Status: 0` | 只读原盘双架构实测结果见下表：双架构 `musl` 均 **27 项全过 `exited=0`**，双架构 `glibc` 推进过 6 项且 `unsupported=0`，全程 0 PANIC/TRAP、原盘只读、帧与根堆回收 `balanced=true` |

默认 `contest` 产物 SHA-256 跨上述全部分离与最终运行（`ItP85ggA`/`LY5hYhwh`/`8QPx2jRU`/`Rsckwm0R`/`UOrNMtOO`/`Dp9AHSkB`）六轮逐字节一致：
- `kernel-rv`：`7337d467a776133bd47564de43488f0f8355b0169e4f27c267b17aa906f603ab`
- `kernel-la`：`e88891726a4e966085bab4c65bac93c1ee5a905297f47988737b1fb28a1cfc7c`

### `libc-bench` 官方原盘复测对比（`run.Dp9AHSkB`，180 s 预算）

| 架构与镜像 | 已输出子项（含真实 `time`/`virt`/`res`/`dirty`） | 结束状态 | 未支持系统调用 | 堆与帧诊断（`contest,syscall-audit-detail`） |
| --- | --- | --- | --- | --- |
| `riscv64` `/musl/libc-bench` | **全 27 项**（`b_malloc_*` ×8、`b_string_*` ×8、`b_pthread_*` ×4、`b_utf8_*` ×2、`b_stdio_*` ×2、`b_regex_*` ×3） | **`Exited(0)`** | `count=158`（全 `233` `madvise`） | `children=27 reaped=28`, `context resumptions=95805`, `refused heap requests=44`, `heap peak-used=2433200`, `frames=259359->259359 live=0` |
| `loongarch64` `/musl/libc-bench` | **全 27 项**（同上） | **`Exited(0)`** | **`count=0`** | `children=27 reaped=28`, `context resumptions=51038`, `refused heap requests=0`, `heap peak-used=2286256`, `frames=259313->259313 live=0` |
| `riscv64` `/glibc/libc-bench` | **6 项**（`b_malloc_sparse`..`b_malloc_big2`） | `TimedOut`（`deadline=1802958344`） | **`count=0`** | `children=7 reaped=8`, `context resumptions=5743`, `refused heap requests=172`, `heap peak-used=2764624`, `frames=259359->259359 live=0` |
| `loongarch64` `/glibc/libc-bench` | **6 项**（`b_malloc_sparse`..`b_malloc_big2`） | `TimedOut`（`deadline=18025598169`） | **`count=0`** | `children=7 reaped=8`, `context resumptions=5512`, `refused heap requests=30`, `heap peak-used=2802528`, `frames=259313->259313 live=0` |

本地核验：`python3 -m unittest discover -s tests/regression -v` 29 项全过（`0.575s`）；远端服务器 `runs` 目录下 `>100M` `*.img` 残留数为 `0`；`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空（`CACHED = 0`）。

## 限制与后续（Phase 2c / 3）

1. 双架构 `/glibc/libc-bench` 在跨过前 6 项后（进入多线程竞争负载方向）仍受单核协作调度缺少周期时间片抢占限制而在 `180 s` 超时（虽 `refused heap requests` 已大幅降至 `172` / `30` 且 `unsupported=0`）。
2. RV64 `/musl/libc-bench` 记录 `158` 次 `madvise(233)` 返回 `-ENOSYS`；可评估按需补充常见 `MADV_DONTNEED`/`MADV_FREE` 语义。
3. 接下来可推进时间片抢占调度 / `futex` 竞争协同、`libctest`（musl `runtest.exe` + `entry-dynamic.exe`）实盘摸底及是否将 `/musl/libc-bench` 纳入默认入口或扩展 LTP。
