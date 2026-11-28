# 2026-11-28 Phase 3v 默认 LTP 测例扩容（每组 12→41 例、四组合计 894 TPASS）

## 问题与目标

本阶段先复核了 `basic` 剩余两项（`mount`/`umount`）在 [vfat-mount.md](../design/vfat-mount.md) 中的真实边界：`mount_vfat(40)` 与 `umount2(39)` 均已实装，原盘返 `-ENOENT` 源于 `pre-20250615` 盘为裸 ext4、不含 MBR 第二分区，不应伪造分区。

随后转向对默认入口增量收益最高的方向：双架构原盘 `/musl/ltp/testcases/bin` 与 `/glibc/ltp/testcases/bin` 共有 2,820 个公共原 ELF，而默认 `ltp-musl`/`ltp-glibc` 仅执行了 12 例。经本地双架构 × 双 libc 对 36 个核心系统调用候选原 ELF 进行实盘筛选（保留 `fstatfs01`/`fsync01`/`getgid01`/`gettid01`/`msync01`/`sysinfo01`/`uname01` 7 项未全过或无 `Summary:` 块的剔除记录），锁定 **29 个**在四组均 `exited=0`、`unsupported=0`、`failed=0`、`broken=0` 且 `Summary: passed > 0` 的原 LTP 测例。

目标：将默认 `ltp-musl`/`ltp-glibc` 由每组 12 例扩至 **41 例**，在 `scripts/check-default-entry.py` 中对全部新增 29 例强制执行逐例边界与 `Summary:` 断言，并完成同归档三连串行服务器验收。

## 设计与实现

- **启动计划上限**：[boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs) 将 `MAX_SELECTED` 由 `12` 扩至 `48`、`MAX_BYTES` 由 `4096` 扩至 `8192`（均为编译期只读切片的解析边界，`Group::selection` 仅持有 `Option<&'a str>`，不增加栈或堆占用）。
- **默认启动计划**：[boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf) 的 `ltp-musl` 与 `ltp-glibc` 各自追加 29 例：`brk01`、`close01`、`dup01`、`dup02`、`dup03`、`dup201`、`dup202`、`exit02`、`ftruncate01`、`futex_wait01`、`futex_wait_bitset01`、`futex_wake01`、`getcwd01`、`getrandom01`–`04`、`getrusage01`–`02`、`gettimeofday01`、`getuid01`、`pread01`、`pwrite01`、`readv01`–`02`、`times01`、`umask01`、`uname02`、`writev01`。
- **检查器**：[check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py) 将全部 29 例纳入 `ADDED_LTP`，确保每例都通过 `RUN LTP CASE` / `FAIL LTP CASE : 0`、单条 `Summary:` 块、`passed > 0`、`failed == broken == 0`、`exited=0` 与 `unsupported_calls == [0, 0, 0]` 校验。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。以下三项运行使用同一未提交源码归档（基线 `9b82eb3`，归档 SHA-256 `e5e625b95e6f8267c6e545e6f62e4e77d43c6a7e91185e0136207c3f8576ca33`），三轮默认产物 `kernel-rv`（`1a4253fc70d2656ba6b155eedc914bf0dae0e5e753912216be4cdcb9d883c7c3`）与 `kernel-la`（`b27c892fcfe13056ee22189142305ad8251f32ae7f08fd57e02e64a2047c1eca`）逐字节一致：

- `run.R3o62K24`（`default-entry-check run.OUXVQt2c`，容器退出 `0`，注：中途本地会话重启后经 `docker wait` 等待自然退出并完整取回日志与内核）：双架构各 16 组 / 160 次顶层 ELF 执行全部通过，帧与根堆均 `balanced=true`：
  - **RV64**（整次 QEMU **266 s**）：`ltp-musl` 41/41 `exited=0`（**223 TPASS**、`failed=0`、`broken=0`）、`ltp-glibc` 41/41 `exited=0`（**224 TPASS**、`failed=0`、`broken=0`），其余 14 组（Basic、BusyBox、Lua、Netperf、iperf3、libc-bench、libctest）零回归。
  - **LA64**（整次 QEMU **257 s**）：`ltp-musl` 41/41 `exited=0`（**223 TPASS**）、`ltp-glibc` 41/41 `exited=0`（**224 TPASS**），其余 14 组零回归。
  - 四组 LTP 合计 **894 TPASS**（较 Phase 3u 的 524 TPASS 增加 **+370 TPASS**）。
- `run.rejhgPj9`（`contest-check`，`Status: 0`，`Evidence fetch status: 0`）：343 项宿主单测、双架构 Clippy、最小盘/空盘/无盘退化全通过。
- `run.OUSNQ5Pa`（`pthread-check`，`Status: 0`，`Evidence fetch status: 0`）：343 项宿主单测、双架构默认/`contest` Clippy 与全套双架构原生探针全通过；本地另通过 29 项 Python 回归并执行 `make all` 重建默认 `kernel-rv`/`kernel-la`。

## 限制与后续

- 离线检查器与 LTP `TPASS` 统计不等于官网平台得分；筛选时剔除的 7 项（`fstatfs01`/`fsync01`/`getgid01`/`gettid01`/`msync01`/`sysinfo01`/`uname01`）留待按需单独定位。
- 工作树已累积 Phase 3q–3v 六个清晰阶段，建议先由用户审阅并授权按功能边界拆分本地 Conventional Commits；未运行官网评测，未执行 Git 暂存或提交。
