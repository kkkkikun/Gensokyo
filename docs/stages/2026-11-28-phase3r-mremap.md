# 2026-11-28 Phase 3r 私有匿名 `mremap(216)` 实现与双架构验证

## 问题与目标

Phase 3q（`run.2rcKsoEa`）在双架构原盘 glibc `libctest` 中各记录了 10 次未支持的 `mremap(216)`。本阶段先通过诊断归档（`run.lTuVhveZ`，归档 SHA-256 `b8887639ed45660a9b185781b438d313284c457b3cb0e021a58919b65ef4e5bd`）定位真实调用者与参数：RV64/LA64 glibc 的 10 次调用均来自 `sscanf_long`（静态与动态各 5 次），均携带 `MREMAP_MAYMOVE`（`flags=1`），将匿名映射由 `0x41000` 逐步倍增至 `0x801000`。

目标：在不改变默认 14 组入口与现有内存回收不变量的前提下，实现私有匿名区域的 `mremap(216)`（支持原地扩展、受阻搬移、缩小与失败回滚），补齐宿主单测与双架构原生探针，并完成双架构定向门禁、原盘 `libctest` 与默认 14 组回归。

## 设计与实现

- **系统调用入口**：[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 注册 `SYS_MREMAP = 216` 分派至 `SyscallOutcome::Memory`；[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 校验 `flags`（支持 `0` 与 `MREMAP_MAYMOVE=1`，非法位或未带 `MAYMOVE` 的 `FIXED`/`DONTUNMAP` 返回 `-EINVAL`，其余 `MREMAP_FIXED`/`MREMAP_DONTUNMAP` 返回 `-EOPNOTSUPP`），成功后调用 `flush_instructions()`。`syscall-audit-detail` 特性下输出调用参数与结果。
- **核心虚存操作**：[user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) 新增 `UserAddressSpace::remap_private_anonymous` 与 `move_anonymous_pages`：
  - 仅允许页对齐、权限一致的连续私有匿名映射，排除 `brk` 堆保留区、共享/文件映射与信号 restorer。
  - 缩小直接调用 `unmap_region` 释放尾部；等长直接返回原地址。
  - 扩展优先原地提交新增零页（`PROT_NONE` 保持 `UserFrame::Reserved`）；若尾部被占且允许 `MREMAP_MAYMOVE`，通过 `find_mapping` 选定新址并在候选页表（`shadow_tables()`）上先完成旧页重映射与新尾页安装，任一步骤失败均保留原映射与数据并归还临时帧。
- **测试覆盖**：[user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) 新增 `anonymous_remap_table_failure_keeps_source_and_frames`（验证页表分配失败时保留原映射且无帧泄漏，宿主单测增至 342 项）；[proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh) 新增 `test_mremap_private_anonymous`（验证原地扩展、受阻拒绝、带 `MREMAP_MAYMOVE` 搬移、旧址释放、缩小截断与非法参数校验，输出 `MREMAP PRIVATE GROW MOVE SHRINK AND GUARD OK`）。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。以下三项运行使用同一未提交源码归档（基线 `9b82eb3`，归档 SHA-256 `a5109f0a75817af226f6a9c111b0167f3a892d78f2fca80251fd46ea09e2e0b9`）：

- `run.pa7AsruV`（`pthread-check`，`Status: 0`，`Evidence fetch status: 0`）：342 项宿主单测、双架构默认与 `contest` Clippy 及全套双架构定向探针全部通过；RV64 与 LA64 `proc-stat` 串口均输出 `MREMAP PRIVATE GROW MOVE SHRINK AND GUARD OK`。
- `run.1aYNPpbr`（`libctest-cases run.OUXVQt2c`，`Task status: 1`，`Evidence fetch status: 0`）：RV64/LA64 musl 维持 217/217（107 静态 + 110 动态），RV64 glibc 177/217（87+90），LA64 glibc 178/217（88+90）。两组 glibc 的 20 次 `mremap` 均原地成功（`0x41000` -> `0x801000`），**四组未支持系统调用计数全部归零（`unsupported syscalls count=0`）**。
- `run.58kj8bf8`（`default-entry-check run.OUXVQt2c`，`Status: 0`，`Evidence fetch status: 0`）：双架构默认 14 组全部通过（RV64 181 s、LA64 178 s），帧与根堆均 `balanced=true`。默认构建产物 `kernel-rv`（`f03d54cfb77ad1c0a408750d0ff07c40c7000f77dd8f2873759b9b9946802bbd`）与 `kernel-la`（`62c13a5f12352aa8cb50650310ef076a28d262ecf7860d604d28d53501135f1e`）与 `run.pa7AsruV` 逐字节一致。

## 限制与后续

- 仅支持连续私有匿名映射与 `flags` 为 `0` 或 `MREMAP_MAYMOVE`；`MREMAP_FIXED`、`MREMAP_DONTUNMAP`、文件/共享映射与跨权限区间暂返回 `-EOPNOTSUPP` / `-EFAULT`。
- `sscanf_long` 此前因 glibc 回退到 `mmap`+`memcpy` 已能通过，因此本阶段消除的是 20 次未支持调用而非提升通过数。`run.1aYNPpbr` 串口进一步暴露出 glibc `libctest` 剩余的真实内核缺口：静态 `pthread_cancel` / `pthread_cancel_points` / `pthread_cancel_sem_wait` 报 `Operation not supported`（glibc 使用信号 32 `SIGCANCEL`），以及 `setvbuf_unget` 超时；动态取消测例另受原盘缺少 `libgcc_s.so.1` 限制。未运行官网评测，未执行 Git 暂存或提交。
