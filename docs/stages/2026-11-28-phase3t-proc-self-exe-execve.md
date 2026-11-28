# 2026-11-28 Phase 3t `execve` `/proc/self/exe` 解析与 `libctest_testcode.sh` 包装脚本实测

## 问题与目标

Phase 3q（`run.XnSnneVy`）中，原盘 `libctest_testcode.sh` 在 RV64 musl/glibc 报 `./run-static.sh: not found`，在 LA64 musl 报 `sh: can't execute './run-static.sh': Exec format error`，仅 LA64 glibc 实际跑出用例。

本阶段先通过本地 `execve` 路径追踪定位根因：
- **RV64 musl 与 RV64 glibc**：BusyBox `ash` 在 `execve("./run-static.sh")` 收到 `-ENOEXEC (-8)` 后，按 Linux 惯例回退调用 `execve("/proc/self/exe", ["ash", "./run-static.sh"])`。此前内核仅在 `readlinkat(78)` 中解析 `/proc/self/exe`，`execve(221)` 直接查 VFS 返回 `-ENOENT (-2)`，导致 `ash` 误报 `not found`。
- **LA64 musl**：BusyBox `sh` 在 `execve("./run-static.sh")` 返回 `-ENOEXEC (-8)` 后不发起任何第二次 `execve`，直接打印 `Exec format error`。按 Linux `execve(2)` 语义，无 `#!` 且非 ELF 的普通文本文件必须返回 `-ENOEXEC`，不应在内核中破坏标准语义做特判。

目标：在 `execve` 路径中按 Linux 语义解析调用方自身的 `/proc/self/exe` 与 `/proc/<pid>/exe`（含脚本 `#!` 解释器位置），同步更新 `/proc/<pid>/stat` `comm` 为真实可执行文件名，补齐宿主单测与双架构原生探针，并完成同归档三连串行服务器验收。

## 设计与实现

- **公共匹配函数**：[exec.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/exec.rs) 新增 `pub fn is_proc_self_exe(canonical: &[u8], pid: u32) -> bool` 与单测 `proc_self_exe_matches_only_self_and_exact_pid`（宿主单测增至 343 项）；[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 公开 `Files::canonical` 并复用该函数（移除重复的私有 `parse_u32_ascii`）。
- **`execve` 解析**：[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 新增 `resolve_proc_exe`，在 `resolve_exec_image` 打开目标映像与解析 `#!` 解释器时，将规范化后的 `/proc/self/exe` 与 `/proc/<tgid>/exe` 映射至调用方当前 `process.exec_path`；`AT_EXECFN`（`input.path`）保留调用者字面路径，`process.exec_path` 与 `ProcComm::from_path(&exec_path)` 记录真实映像路径与基名。非自身 PID（如 `/proc/999999/exe`）继续回落 VFS 返回 `-ENOENT`。
- **双架构原生探针**：[proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 新增 `test_exec_proc_self_exe` 与无 `O_CLOEXEC` 哨兵描述符（fd 42）重入检验，覆盖 `/proc/999999/exe` 返回 `-ENOENT`、`/proc/self/exe` 与 `/proc/<pid>/exe` 自我重执行，以及重执行后 `readlinkat("/proc/self/exe")` 仍指向 `/musl/basic/proc_stat_probe`；[proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh) 校验 `EXEC PROC SELF EXE AND PID EXE OK` 与 `children=39 reaped=40`。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20，16 逻辑 CPU 串行执行，只读复用 `run.OUXVQt2c` 原盘。以下三项运行使用同一未提交源码归档（基线 `9b82eb3`，归档 SHA-256 `3de03676af6b3000e08b68b1a30b76c1a1a83f8732de8dd4c27654bb9a125e10`），三轮默认产物 `kernel-rv`（`b05f019f779baa17d7c6baae3fb9815601f92ea8ab6b99562e7dfa8785d81c72`）与 `kernel-la`（`13fdf4c38cd2f4c9bc76c7c79989721de495d8ad5bdfea5e2b874e163816c235`）逐字节一致：

- `run.IJt7iwBq`（`pthread-check`，`Status: 0`，`Evidence fetch status: 0`）：343 项宿主单测、双架构默认与 `contest` Clippy、全套双架构定向探针（含 `exec-probe` 及双架构 `EXEC PROC SELF EXE AND PID EXE OK`）全通过；本地另通过 29 项 Python 回归。
- `run.IB7wozsJ`（`libctest-suite run.OUXVQt2c`，`Task status: 1`，`Evidence fetch status: 0`）：四组均 `unsupported syscalls count=0`，原盘 `libctest_testcode.sh` 包装脚本结果如下：
  - **RV64 musl**：0/217 → **217/217**（静态 107/107、动态 110/110，QEMU 18 s）
  - **RV64 glibc**：0/217 → **179/217**（静态 89/107、动态 90/110，QEMU 46 s）
  - **LA64 glibc**：178/217 → **179/217**（静态 89/107、动态 90/110，QEMU 52 s）
  - **LA64 musl**：0/217（上游 BusyBox `sh` 在 `-ENOEXEC` 后不发起回退 `execve`；显式解释入口 `libctest-cases` 维持 217/217）
- `run.5pgypFxQ`（`default-entry-check run.OUXVQt2c`，`Status: 0`，`Evidence fetch status: 0`）：双架构默认 14 组全部通过（RV64 183 s），帧与根堆均 `balanced=true`。本地已执行 `make all` 重建默认 `kernel-rv`/`kernel-la`。

## 限制与后续

- 仅解析调用方自身 `/proc/self/exe` 与 `/proc/<tgid>/exe` 的 `execve` 路径；跨进程 `/proc/<other_pid>/exe` 与普通 `openat("/proc/self/exe")` 暂未开放。
- 后续可评估将已全量通关的 `libctest`（musl，约 17–18 s/架构）或 `UnixBench` 代表项纳入默认启动计划，或按用户明确授权拆分提交 Phase 3q–3t。未运行官网评测，未执行 Git 暂存或提交。
