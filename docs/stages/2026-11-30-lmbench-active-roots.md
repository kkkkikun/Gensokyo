# 2026-11-30 lmbench 超时根因定位、ActiveRoots 页表根缓存与预算调整

## 问题与根因

此前服务器完整双架构默认入口验证中，`lmbench` 组在 `900 s` 预算下偶发超时（`run.LHpUHP9S` RV64、`run.nmdrjrqe` 双架构、`run.4sBexIkR` LA64），而同轮 `iozone`（105.0–105.1 s）与 `UnixBench`（423.2–423.3 s）耗时波动均小于 0.5 s。

结合原盘 `lmbench_all` 反汇编（`init_timing` / `time_N` / `start` / `stop`）、Phase 3h 时钟采样日志（`logs/phase3h-timing.2IP2qoTj/serial.log`）、服务器完整串口对账与本地实测，确认两层原因：

1. **900 s 超时波动的直接根因**：`lmbench_testcode.sh` 依次启动 22 次 `./lmbench_all`，每次都会运行 `init_timing()`，在 `[5000, 10000, 50000, 100000]` µs 上测试纯用户态指针追逐循环 `time_N` 对 `(1.015, 1.020, 1.035)` 倍率是否满足 `0.0025`（0.25%）线性误差。QEMU TCG 下 `rdtime`/`rdtime.d` 映射宿主墙钟，纯用户态循环存在约 0.3%–1.2% 宿主抖动（实证 `50128 µs` vs `50751 µs` 达 1.24%），导致单次调用常回退到 `long_enough = 1,000,000 µs`（1 s）。回退后 `benchmp` 动态拉长迭代次数填满 1 s，即便最轻量的 `lat_syscall -P 1 null`（2 µs/次）本地实测也需 **45.5 s**，`lat_fs` 文件数由 ~20–55 暴涨至 ~3,600–5,300，`lat_proc` 派生子进程由 ~380 暴涨至 ~3,000–6,200。当 22 次调用中有 20 次左右触发回退时，总时长超过 900 s 看门狗。
2. **通用内核热路径开销**：
   - `user::resume_user` / `enter_user_slice` 每次切入和退出 `UserEvent` 系统调用均执行完整的 `activate(user_roots)` + `activate(kernel_roots)`（RV64 每次 `activate` 含两次全量 `sfence.vma`，LA64 含完整 CSR 重写与 `invtlb 0`），导致同一进程连续系统调用平白承受大量冗余 TLB 刷新（`Simple read/write` 达 52–57 µs）。
   - `process.rs::service_file` 路径快速判定中，空路径（`prefix[0] == 0`，如 glibc `newfstatat(fd, "", AT_EMPTY_PATH)` / `statx`）落入默认分支触发 `refresh_proc`，使 glibc `Simple fstat` 高达 `189.85 µs`。

## 设计与实现

保持原盘脚本、原盘 ELF、真实时钟语义与 `lmbench` 自动校准不变（未设置 `ENOUGH`/`LOOP_O`/`TIMING_O`），落地三项通用改动：

1. **进程族活动页表根缓存 `ActiveRoots`**（[kernel/src/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user.rs)、[kernel/src/process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）：
   - 在 `Family` 内持有 `ActiveRoots`（单核 `SIE=0`），跟踪当前硬件激活的页表根。同进程恢复执行（`space.roots() == active_roots`）跳过 `activate()` 与 TLB 刷新；跨进程切换仅执行 1 次 `activate()`。
   - **安全不变量**：在 `Family::drop`、`finish_process`（释放 `UserAddressSpace` 前）、`SYS_EXECVE`（替换旧 `space` 前）、`UserEvent::Memory`（`mmap`/`munmap`/`mprotect`/`mremap`/`shmat`/`shmdt` 变更 PTE 前）与 `UserEvent::PageFault` 路径均先恢复 `kernel_roots` 并刷新 TLB；`ActiveRoots::drop` 兜底恢复 `kernel_roots`。
2. **首次信号跳板页映射 TLB 刷新**（[kernel/src/mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs)、[kernel/src/signal_frame.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/signal_frame.rs)）：
   - 首轮服务器全量回归 `run.xynGOdBU` 捕获 LA64 `tgkill01`（musl/glibc）报 `TBROK: Test killed by SIGSEGV!`：根因为 `ActiveRoots` 保持用户根激活时，`signal_frame::enter` 首次调用 `install_signal_restorer` 映射私有 RX 跳板页仅执行了 `flush_instructions()`（`ibar 0`），未在 LA64 软件 TLB 重填路径刷新 TLB。
   - 修改 `install_signal_restorer` 返回 `(address, newly_installed)`，仅在每进程首次新映射跳板页时调用 `crate::arch::paging::flush()` + `flush_instructions()`，既消除 LA64 `tgkill01` 回归，又保持后续信号投递热路径无额外 TLB 刷新。
3. **空路径 `*at` 快速跳过 `refresh_proc` 与 `lmbench` 预算放宽**（[kernel/src/process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)、[kernel/src/boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)、[config/boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf)、[config/boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)）：
   - `prefix[0] == 0` 时对 `statfs`/`truncate` 返回 `false`，对 `*at` 系列仅在 `fd_is_proc(dirfd)` 时刷新 `/proc`。
   - `MAX_BUDGET_SECONDS` 由 `900` 扩至 `1200`，同步更新默认计划中双架构 `lmbench-musl`/`lmbench-glibc` 预算至 `1200 s` 及 `boot_plan.rs` 单测。

## 验证证据

代码版本：基于 `HEAD = 95112513fa8dea94e5847bcdfda70b708ff6cf5d` 加未提交的 178 例 LTP 改动与本轮改动（尚未提交）。

- **本地验证**：`make check`（`cargo fmt --check`、343 宿主单测、双架构默认 Clippy）、双架构离线 `contest` Clippy `-D warnings`、29 项 Python 回归与 `make all` 全通过；本地 LA64 `tgkill01` 修复前后对照由 `TBROK: SIGSEGV`（`Exited(2)`）转为 musl/glibc 双 `TPASS`（`exited=0`）。
- **服务器保留的首轮回归证据**：`run.VBWvQ3aQ`（`pthread-check`，0）、`run.0WPpKCpS`（`contest-check`，0）、`run.xynGOdBU`（`default-entry-check run.OUXVQt2c`，状态 1：双架构均完成 24/24 组且四组 `lmbench` 零超时，RV64 全通过；LA64 捕获 `tgkill01` 回归）。
- **修复后同一源码串行三连验收**（固定比赛容器 `sha256:8d501be5...`，QEMU 10.0.2，Rust `nightly-2025-05-20`，1 GiB 单核，只读原盘 `run.OUXVQt2c`，三轮默认内核逐字节一致）：
  - `kernel-rv` SHA-256：`35b4d07ecb986e6cc1606763e280acb69926c7ca124f7c3d1afa98b77603c9a1`
  - `kernel-la` SHA-256：`6041afd6ba7c3ab37662addd6f5d6976adfca095a400bbed3bc46904c62caa7c`
  - **`run.RqTugZfN`**（`pthread-check`，退出 `0`）：343 宿主单测、双架构默认/`contest` Clippy、全套双架构定向探针通过。
  - **`run.zrX3rMQD`**（`contest-check`，退出 `0`）：双架构最小盘、空盘、无盘启动退化通过。
  - **`run.87gMh8ir`**（`default-entry-check run.OUXVQt2c`，退出 `0`，证据 `logs/remote/run.87gMh8ir/logs/default-entry.sCH7CMr2/`）：
    - **RV64**：24/24 组全通过，墙钟 `2763 s`，QEMU 退出 0，原盘哈希不变（`95973543db6b84a9...`），串口 SHA-256 `1fd36df9e8440636b723a79ba4df7f8c4bcdc6ec94b775b8651b9bb1749c02bf`，LTP musl **836** / glibc **838**（`failed=broken=warnings=0`），帧与根堆平衡。
    - **LA64**：24/24 组全通过，墙钟 `3092 s`，QEMU 退出 0，原盘哈希不变（`1aa79d03cf41e2a8...`），串口 SHA-256 `c76676e879bb96f2c6f71906cbe25f6be4fc5708578b2654a8449ebf074da700`，LTP musl **830** / glibc **838**（`failed=broken=warnings=0`，含 `tgkill01` 通过），帧与根堆平衡。

### `lmbench` 实测性能对比（同服务器 RV64 glibc：`run.GT73Zp7G` 基线 vs `run.87gMh8ir` 优化后）

| 指标 | 基线（`run.GT73Zp7G`） | 优化后（`run.87gMh8ir`） | 变化 |
| --- | ---: | ---: | --- |
| `Simple read` | 57.37 µs | **17.34 µs** | 3.3× 加速 |
| `Simple write` | 52.68 µs | **16.51 µs** | 3.2× 加速 |
| `Simple stat` | 97.67 µs | **42.79 µs** | 2.3× 加速 |
| `Simple fstat`（glibc） | 189.85 µs | **21.27 µs** | **8.9× 加速** |
| `Simple open/close` | 156.75 µs | **61.29 µs** | 2.6× 加速 |
| `Select on 100 fd's` | 69.48 µs | **30.62 µs** | 2.3× 加速 |
| `Signal handler installation` | 56.26 µs | **18.17 µs** | 3.1× 加速 |
| `Signal handler overhead` | 68.33 µs | **26.54 µs** | 2.6× 加速 |
| `Pipe latency` | 297.27 µs | **217.33 µs** | 1.4× 加速 |
| `lmdd` 写带宽 | 100,151 KB/s | **204,640 KB/s** | 2.0× 加速 |
| `Pipe bandwidth` | 23.54 MB/s | **32.16 MB/s** | 1.4× 加速 |
| `bw_file_rd` (`io_only` / `open2close`) | 376.98 / 345.15 MB/s | **632.09 / 616.60 MB/s** | 1.7–1.8× 加速 |
| `lat_ctx ovr` | 125.03 µs | **43.52 µs** | 2.9× 加速 |

## 已知限制

- QEMU TCG 宿主抖动仍会导致部分 `lmbench_all` 调用触发 `1,000,000 µs` 自动校准回退（如本轮 RV64 musl 与 LA64 glibc 的 `lat_fs` 0k 仍为 9362 / 12433 文件），`1200 s` 预算为最坏回退提供充足余量，避免被己方看门狗截断。
- Basic 四组仍为 30/32（缺 `mount`/`umount`），LA64 musl `cyclictest` 仍为已知基线失败，官网实测得分待推送复评后确认。
