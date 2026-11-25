# 跨进程 `futex` 等待唤醒与捕获 `SIGPIPE` 信号帧投递

RV64 与 LA64 共用 [futex.rs](../../kernel/src/futex.rs)、[signal.rs](../../kernel/src/task/signal.rs)、[syscall.rs](../../kernel/src/syscall.rs) 与 [process.rs](../../kernel/src/process.rs)，为原 LTP 跨进程同步检查点（`tst_checkpoint_wait`/`tst_checkpoint_wake`）与捕获 `SIGPIPE` 处理程序提供统一语义，无需任何测例名或用户库特判。

## `futex(2)`（系统调用号 `98`）

- **操作码与错误前置**（[futex.rs](../../kernel/src/futex.rs) `decode`）：
  - 仅接受 `FUTEX_WAIT (0)`、`FUTEX_WAKE (1)`、`FUTEX_WAIT_BITSET (9)` 与 `FUTEX_WAKE_BITSET (10)`（可组合 `FUTEX_PRIVATE_FLAG (128)`，仅 `FUTEX_WAIT_BITSET` 可组合 `FUTEX_CLOCK_REALTIME (256)`）。
  - 实测宿主 Linux v6.12 验证后保持一致语义：`WAIT|CLOCK_REALTIME`、`WAKE|CLOCK_REALTIME`、`WAKE_BITSET|CLOCK_REALTIME` 及 PI/requeue 等未知操作返回 `-38`（`-ENOSYS`）；`*_BITSET` 且 `val3 == 0` 返回 `-22`（`-EINVAL`）；负 `FUTEX_WAKE` 唤醒数量规约为 `0`（返回 `0`，而非 `-EINVAL`）。
- **地址、超时与键区分**（[syscall.rs](../../kernel/src/syscall.rs) `futex_deadline`、[process.rs](../../kernel/src/process.rs) `futex_key`/`service_futex`）：
  - `FUTEX_WAIT*` 先于 `*uaddr != val` 读取并校验非空 `timeout`（`EFAULT = -14`、负秒或 `nsec >= 1_000_000_000` 返回 `-22`），相对超时（`WAIT`）与绝对截止（`WAIT_BITSET`）共用单调硬件周期。
  - `futex_key` 检查 `4` 字节对齐（未对齐 `-22`）、可读用户权限与非设备映射（失败 `-14`）；私有键 `Key::Private { pid, incarnation, address }` 绑定当前任务实例；共享键 `Key::Shared(mapping.physical)` 直接使用页内字节精度物理地址（[paging.rs](../../kernel/src/mm/paging.rs) `PageTables::translate` 已加上 `address % size` 偏移），跨 `fork()` 继承相同 `MAP_SHARED` 文件页租约且隔离同页不同偏移词。
  - 若 `*uaddr != val`（32 位小端读）返回 `-11`（`-EAGAIN`）；已到期直接返回 `-110`（`-ETIMEDOUT`）；否则以单调递增 `Family::futex_seq` 挂起至 `State::FutexWaiting`（`/proc/<pid>/stat` 显示 `'S'`）。
  - `FUTEX_WAKE*` 按 `(wait_key == key && (wait_bitset & bitset) != 0)` 以 `sequence` 升序（FIFO）唤醒至多 `count` 个等待者（写回返回值 `0`），并返回实际唤醒数量。
  - 硬件定时到期写回 `-110`；捕获信号在 [process.rs](../../kernel/src/process.rs) `deliver_caught` 中终止 `FutexWaiting` 并固定写回 `-4`（`-EINTR`，即使设置 `SA_RESTART` 亦不自动重启）。

## 捕获 `SIGPIPE` 信号帧投递

- **共用用户信号帧引擎**（[signal.rs](../../kernel/src/task/signal.rs)、[process.rs](../../kernel/src/process.rs)）：
  - 将 `CAUGHT_SIGNALS` 从单元素 `[SIGINT]` 扩展为 `[SIGINT, SIGPIPE]`，`SignalState` 新增 `pipe_sender: u32`，支持同步断管写 `raise_pipe()`（`pipe_sender = 0`）与 `kill(pid/pgid, SIGPIPE)`（`queue_termination` 携带 `caller.get()`）。
  - `rt_sigprocmask` 解封待决捕获信号时不再对 `SIGPIPE` 拒绝 `-EOPNOTSUPP`（仅保留无用户帧支持的 `[SIGALRM, SIGTERM]`）。
  - `FileOutcome::Signal(SIGPIPE)`（[file.rs](../../kernel/src/file.rs) 断管 `write`/`writev`/`pwrite64`）在默认处置下保持同步终止；对 `SIG_IGN` 或已捕获句柄设置系统调用返回值 `-32`（`-EPIPE`）并将任务置回 `State::Ready`，随后由调度器 `deliver_pending` -> `deliver_caught` 构造架构原生信号帧并保存含 `-32` 返回值的续体，使用户处理函数运行并用 `rt_sigreturn` 恢复原调用方信号掩码及 `-EPIPE` 返回值。若 `SIGPIPE` 处于阻塞掩码中，则先返回 `-32` 并推迟至 `rt_sigprocmask` 解除阻塞时再投递。

## 双架构一致性与当前边界

- 全部更改位于架构无关的内核模块并已在 RV64 与 LA64 通过 `cargo +nightly-2025-05-20 test --lib`（`302 passed`）、4 组 Clippy `-D warnings`、`tests/user/proc-stat.c` 正反例与 `tests/user/abi-compat.c` 校验。
- **保留限制**：
  - `futex` 暂不支持 PI、`FUTEX_REQUEUE`/`CMP_REQUEUE` 与 `FUTEX_WAKE_OP`（返回 `-ENOSYS`），且跨进程共享 futex 仍依赖文件后端 `MAP_SHARED`（尚无 `MAP_SHARED | MAP_ANONYMOUS`）。
  - 原 LTP `pipe13` 第 4 轮并发拉起 `100` 个常驻子进程（迭代 1–3 为 `2`/`10`/`27` 个）触发既有固定 `2 MiB` 内核堆 `vm-metadata=1`（先于 `MAX_LIVE_PROCESSES = 64` 上限）并返回 `-ENOMEM`；按既定不变量（[elf-lifetime.md](elf-lifetime.md)）不通过放大堆常数绕过，该并发上限与 `SIGTERM`/`SIGALRM` 捕获 `-EOPNOTSUPP` 均留存作后续演进边界。
