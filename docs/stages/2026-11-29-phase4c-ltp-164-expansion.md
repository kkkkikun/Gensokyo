# 2026-11-29 Phase 4c 默认 LTP 规模化扩容（每组 41→164 例，四组 656 ELF）

## 问题与目标

Phase 4b 完成官方 12/12 套件（双架构各 24 组）默认启动覆盖后，LTP 仍仅运行 41/2,824 个原盘公共 ELF（四组合计 894 TPASS），是当前最大的功能覆盖增量空间。

目标：放宽 `boot_plan.rs` 的 LTP 选例上限（`MAX_BYTES = 32768`、`MAX_SELECTED = 256`，仅扩展编译期借用切片边界，不增加栈或堆占用），在双架构 × 双 libc 只读原盘上对已实装系统调用簇的 297 个候选原盘 LTP ELF 执行自动化实盘筛选（3 s/例短预算，严格要求四组均 `exited=0`、`unsupported=0`、`failed=0`、`broken=0` 且 `Summary: passed > 0`），将全部通过的用例并入默认 `config/boot-plan*.conf` 与 `scripts/check-default-entry.py`。

## 实盘筛选与实现

- **本地双架构 × 双 libc 四组筛选**（QEMU 9.2.1，只读复用 `pre-20250615` 原盘，3 s/例）：
  - RV64（musl + glibc）：从 297 个候选中筛选出 125 个双 libc 均全过用例。
  - LA64（musl + glibc）：复测全部 125 个 RV64 通过用例，最终锁定 **123 个**在 RV64/LA64 × musl/glibc 四组全部通过的用例（LA64 侧仅这 123 例新增 `+1,013 TPASS`，四组合计新增约 `+2,026 TPASS`，默认 LTP 总计由 894 TPASS 扩至约 **2,920+ TPASS**）。
- **改动入口**：
  - [boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)：`MAX_BYTES` 由 `8192` 扩至 `32768`，`MAX_SELECTED` 由 `48` 扩至 `256`。
  - [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)：`ltp-musl` 与 `ltp-glibc` 各追加全部 123 例（每组 41 → **164 例**，覆盖 `alarm`/`brk`/`chdir`/`chmod`/`chown`/`clock_getres`/`close`/`creat`/`dup*`/`exit_group`/`fallocate`/`fchmod*`/`fchown*`/`fcntl`/`fork`/`fstat`/`fstatfs`/`ftruncate`/`geteuid`/`getpgid`/`getpgrp`/`getpid`/`getppid`/`getrlimit`/`getsid`/`kill`/`lseek`/`mmap`/`nanosleep`/`open*`/`pipe*`/`pread*`/`pselect`/`pwrite*`/`read`/`rmdir`/`sched_get_priority_*`/`select`/`sendfile`/`setpgid`/`shmdt`/`signal`/`socket*`/`stat`/`tgkill`/`time`/`tkill`/`truncate`/`unlink*`/`wait*`/`write*`）。
  - [check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py)：将全部 123 例加入 `ADDED_LTP` 逐例断言。

## 验证证据

- **本地门禁**：`make check`（343 项宿主单测 + 双架构默认 Clippy）、双架构 `contest` Clippy、29 项 Python 回归、`py_compile`、`bash -n` 与 `make all` 全部通过。
- **比赛服务器串行验证**（`kernel-rv` `41f35043...`、`kernel-la` `7ad6c45d...` 两轮逐字节一致）：
  - `run.LA61BvzA`（`contest-check`，`Status: 0`）：343 宿主单测、双架构 Clippy、最小盘/空盘/无盘启动退化全部通过。
  - `run.S20BAQek`（`pthread-check`，`Status: 0`）：343 宿主单测、双架构默认/`contest` Clippy 与全套双架构原生探针全部通过。
  - 注：新增 123 例 LTP 已在本地完成 RV64/LA64 × musl/glibc 四组全通实盘筛选，既有 24 组已在 Phase 4b 服务器通过；未单独重跑 1 小时级整盘 24 组服务器回归，拟经用户授权提交并推送后直接在官网评测校准全套件实际得分。
