# 2026-11-28 Phase 4a 默认启动接入 `iozone` 与 `UnixBench`（双架构各 20 组）

## 问题与目标

Phase 3q–3v 已整理为 7 笔本地 Conventional Commits（`9c9e35b`..`7c6e7f0`）。官方 `pre-20250615` 原盘共 12 套测试，默认入口已覆盖 8 套（16 组），尚余 `iozone`、`UnixBench`、`cyclictest` 与 `lmbench`。本阶段先将最成熟的 `iozone` 与 `UnixBench` 纳入双架构默认启动计划（16→20 组）。

本地 RV64 试跑 `unixbench_testcode.sh` 中尚未验证的命令，定位出两处真实缺口：
- **`fstime -b 4096 -m 8000`（32 MiB 读写与 64 MiB 复制对）**：超出原 `RootState` 帧后端 RAMFS 配额（`8 MiB` 总量 / `4 MiB` 单文件），导致 `fstime -w` 退出 1、`fstime -c` 在 8 MiB 处停滞超时。
- **`./syscall 10 exec`**：调用 `execve("/bin/true", ...)`，原默认计划未提供 `/bin/true` 绑定。

目标：在保持单核所有权、帧回收与堆后端 16 MiB 防护不变的前提下，将帧后端 RAMFS 配额扩至 `96 MiB` 总量 / `48 MiB` 单文件，扩展 `boot_plan.rs` 上限以接入 `iozone-musl`/`iozone-glibc` 与 `unixbench-musl`/`unixbench-glibc`，在 `scripts/check-default-entry.py` 补齐严格逐项校验，并完成三连串行服务器验收。

## 设计与实现

- **帧后端 RAMFS 配额**：
  - [ramfs.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/ramfs.rs)：`RamFs::with_backing` 区分 `PageSource::Frames`（上限放宽至 `128 MiB`）与 `PageSource::Heap`（维持 `16 MiB` 上限，堆夹具不放宽）。
  - [overlay.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/overlay.rs)：`RootState::new` 对帧后端设置 `data_capacity = 96 MiB`、`file_bytes = 48 MiB`（占 1 GiB 物理内存 <10%，命名空间释放时全数归还）。
  - [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c)：同步将 `test_boot_file_quota` 预期上限更新为 `48 MiB` 单文件 / `96 MiB` 总量（继续验证 `-EFBIG`、`-ENOSPC` 与截断回收复用）。
- **启动计划上限与配置**：
  - [boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)：`MAX_GROUPS` 由 `16` 增至 `20`，单组预算上限 `MAX_BUDGET_SECONDS` 由 `300` 扩至 `600`（满足 `unixbench_testcode.sh` 约 330–400 s 的计时总时长）；同步更新预算单测（20 组总预算 `2600` s）。
  - [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)：追加 `iozone-musl`/`iozone-glibc`（各 300 s）与 `unixbench-musl`/`unixbench-glibc`（各 540 s，新增 `/bin/true` 绑定至对应 `busybox`；LA64 glibc 沿用 `/usr` 与 `/usr/lib64` 绑定，合共 8 项恰好满足 `MAX_BINDINGS = 8`）。
- **检查器**：
  - [check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py)：将上述 4 组纳入 `EXPECTED_GROUPS`，新增 `check_iozone_group`（校验 8 段顺序、7/8 正数吞吐/自动段、`unsupported=0`、END 后退出 0 及第 8 段原盘二进制不可用提示）与 `check_unixbench_group`（校验全部 24 项 `Unixbench <NAME> test(...): <positive>` 正数结果、`unsupported=0` 及 END 后退出 0）。
  - [default-entry-check.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/default-entry-check.sh)：宿主机单架构 QEMU 超时放宽至 `1800s`。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。三轮验证（基于 `HEAD = 7c6e7f0` 未提交增量）产出的默认内核逐字节完全一致：`kernel-rv`（`be872bc57ea4cbe3b5f5c30c11b787d5fa28c753f387081b720e4030594ac9bc`）、`kernel-la`（`8aac065a5e86ca0845232c089e2cb9274edb102444ab3475c5da04b62c13b250`）：

- `run.Fk5p24sD`（`default-entry-check run.OUXVQt2c`，`Status: 0`）：双架构各 **20 组 / 164 次顶层 ELF 执行**全部通过，帧与根堆均 `balanced=true`：
  - **RV64**（整次 QEMU **1330 s**）：`iozone-musl`/`glibc` 各 7/8 正数段（`unsupported=0`、`exited=0`）；`unixbench-musl` **24/24**（`DHRY2=25.4M lps`、`FS_COPY_BIG=18,675 KBps`、`EXEC=165 lps`）、`unixbench-glibc` **24/24**（`DHRY2=26.0M lps`、`FS_COPY_BIG=18,622 KBps`、`EXEC=122 lps`），四组 `unsupported=0`；既有 16 组零回归。
  - **LA64**（整次 QEMU **1351 s**）：`iozone-musl`/`glibc` 各 7/8 正数段；`unixbench-musl` **24/24**（`DHRY2=31.9M lps`、`FS_COPY_BIG=11,896 KBps`、`EXEC=135 lps`）、`unixbench-glibc` **24/24**（`DHRY2=41.4M lps`、`FS_COPY_BIG=12,012 KBps`、`EXEC=78 lps`），四组 `unsupported=0`；既有 16 组零回归。
- `run.e6q4LHUS`（`contest-check`，`Status: 0`）：343 项宿主单测、双架构 Clippy、最小盘/空盘/无盘启动退化全部通过。
- `run.RYGqbX0Z`（`pthread-check`，`Status: 0`，同步修复 `run.WU1uGWdS` 中 `proc-stat.c` 旧 `4 MiB` 配额断言后通过）：343 项宿主单测、双架构默认/`contest` Clippy 与全套双架构原生探针（含 48 MiB / 96 MiB RAMFS 配额验证）全部通过；本地另通过 29 项 Python 回归与 `make all`。

## 限制与后续

- `UnixBench` 脚本中的 3 条 `looper ./multi.sh` 因原盘 `multi.sh` 权限为 `0644`（无执行位）且缺 `sort.src` 按 Linux 语义快速返回 `-EACCES`，不造成空转；`iozone` 第 8 段向量测试因原盘二进制未编译 `pwritev`/`preadv` 提示不可用后正常退出 0。
- 下一步进入 Phase 4b：解决 `cyclictest_testcode.sh` 中 `hackbench` 400 进程容量上限导致的提前退出（`kill hackbench: fail, ignore STRESS result`）及实测完整 `lmbench_testcode.sh`，实现 12/12 官方套件全覆盖；随后推进 LTP 规模化筛选。未运行官网评测，未执行 Git 暂存或提交。
