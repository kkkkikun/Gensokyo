# 2026-11-27 Phase 3d `lmbench` 原盘基线、`/proc` 快速路径、`mkdir("/")`、`SIGUSR1`/`SIGUSR2` 与 `SA_RESTART`

以本地里程碑提交 `ed1c7eb`（及工作树 Phase 3b/3c 增量）为基础，对只读官方原盘 `lmbench_testcode.sh` 开展双架构、双 libc 基线摸底并修复暴露出的核心内核缺陷。

## 问题定位与实现

1. **非 `/proc` 系统调用跳过全量 `refresh_proc`**：本地 RV64 基线（`logs/phase3d-lmbench.TYXrf2Gy/`）发现 `service_file` 与 `UserEvent::Memory` 在每次文件/内存调用前均无条件刷新 `ReadOnlyProc`（遍历全部进程与页表）。在 [file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 新增 `fd_is_proc`/`cwd_is_proc`，在 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 仅对路径前缀为 `/proc`、当前目录位于 `/proc` 或目标 FD 为 `Node::Proc` 的调用执行 `refresh_proc`，并移除 `UserEvent::Memory` 的无效刷新。
2. **`mkdir("/")` 返回 `-EEXIST`**：`lmbench_testcode.sh` 执行 `mkdir -p /var/tmp` 时因 `ReadOnlyProc::create` / `RootOverlay::create` 对 `"/"` 返回 `InvalidName`（`-EINVAL`）失败。在 [procfs.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/procfs.rs) 与 [overlay.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/overlay.rs) 改为对 `"/"` 返回 `FsError::AlreadyExists`（`-17 EEXIST`）。
3. **捕获 `SIGUSR1`/`SIGUSR2` 与 `SA_RESTART`**：
   - 在 [signal.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/signal.rs) 与 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 接入 `SIGUSR1 (10)` 与 `SIGUSR2 (12)` 的默认终止与捕获信号帧交付，解锁 `lmbench` `lat_sig catch`。
   - 串行回归 `run.rxSLz3cL` 在 LA64 `futex_wait02` 捕获真实回归：LTP 父进程在 `waitpid` 中收到带 `SA_RESTART (0x1000_0000)` 标志的 `SIGUSR1` 时被错误打断返回 `EINTR`。在 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 的 `deliver_pending` 中为 `State::Waiting` 实现 `SA_RESTART`（`context.pc = context.pc.wrapping_sub(4)`，在 `rt_sigreturn` 后以原始寄存器重执行 4 字节 `ecall`/`syscall`）。
4. **双架构探针与原盘入口**：在 [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh) 新增 `test_mkdir_root_and_sigusr1`（`MKDIR ROOT EEXIST AND CAUGHT SIGUSR1 OK`，含 `SA_RESTART` `wait4` 复现）；新增 [lmbench-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/lmbench-probe.sh) 与 `scripts/remote.sh lmbench-baseline`。

## 中间失败与最终验证

- **保留中间失败**：
  - `run.AKuehZQp`：`proc-stat.c` 新增探针误写未定义的 `struct sigaction_raw` 导致编译失败，已改为 `unsigned long act[4]`。
  - `run.rxSLz3cL`（归档 `299140eb...`）：`default-entry-check` 在 LA64 捕获 `futex_wait02` `waitpid` 返回 `EINTR`，驱动实现 `SA_RESTART`。
- **原盘 `lmbench-baseline` 观测**（`run.n1HIHzpb`，归档 `299140eb...`，同归档 `run.jXJoNimb` `pthread-check` 通过）：
  - RV64 `musl`/`glibc` 与 LA64 `musl`/`glibc` 四组均跑通前 9 项基准且 `unsupported syscalls count=0`：`Simple syscall`（RV64 `2.08–2.28 us` / LA64 `0.92–1.07 us`）、`Simple read`、`Simple write`、`Simple stat`、`Simple fstat`、`Simple open/close`、`Select on 100 fd's`、`Signal handler installation`、`Signal handler overhead`。
  - 四组随后在第 10 项 `lat_sig -P 1 prot lat_sig` 报 `mmap: Not supported` 后于 `180 s` 超时（帧与根堆均 `balanced=true`）。
- **最终冻结归档验证**（`SA_RESTART` 修复后，源码归档 `d45410c7bb0938eda16cea3de460dbb39ac3e8813f0c03391abd2eb979d172bb`，基于 `ed1c7eb`，本地 `fmt` + 338 宿主单测 + 四组 Clippy 通过）：

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.gYrkJPa0` | `bash scripts/remote.sh pthread-check` | `Status: 0`，338 项宿主单测、双架构 `MKDIR ROOT EEXIST AND CAUGHT SIGUSR1 OK`（含 `SA_RESTART` `wait4`）及全部核心探针通过 |
| `run.p774p739` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0`，双架构各 8 组默认入口（含 `futex_wait02`）与资源回收全部通过 |

两轮恢复的默认内核逐字节一致：
- `kernel-rv`：`145197a2a07405554303b2b36b844eed49910f5ab8b00798552f24a8d73a1e63`
- `kernel-la`：`36affc88ae0adc9491c0e7a71a904c555d2017332f491c8be03142316bb9095d`

## 已知限制与后续工作

- `lmbench` 剩余子测待补齐：`lat_sig prot` 所需的只读文件 `MAP_SHARED` 映射（当前报 `mmap: Not supported`）与用户捕获 `SIGSEGV` 交付，以及后续 `lat_pipe`/`lat_proc`/`lmdd`/`lat_pagefault`/`lat_mmap`/`lat_fs`/`bw_*`/`lat_ctx` 观测。
- `SA_RESTART` 当前覆盖 `State::Waiting`（`wait4`），慢速文件/管道读写的自动重启留待按需扩展。
- Phase 3b/3c/3d 均为基于 `ed1c7eb` 的未提交增量，待用户审阅授权提交。
