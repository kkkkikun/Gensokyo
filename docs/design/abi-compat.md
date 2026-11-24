# 动态链接与 POSIX 兼容增量设计

2026-11-23后续增量：execve（历史/后续路径 `exec.md`，本检查点未包含）接入RV单线程私有mm事务替换，保留PID/限额/组会话，重置成功所需FD/signal/thread/context。下文早期“execve未实现”是该阶段历史边界；新机制不代表CLONE_VM/全signal/LA用户或完整Linux exec。


2026-11-23扩展：NOFILE设计（历史/后续路径 `nofile.md`，本检查点未包含）取代下文原prlimit“所有配额变化均拒绝/排除Zombie”的旧边界。当前NOFILE为Task实际可变/继承元数据，支持163/164/261、旧输出EFAULT后的已提交状态与实际FD分配限制；其他资源仍固定查询/变化拒绝，不宣称完整rlimit。历史阶段记录保留。


2026-11-23接手复审补充：后续所有权/FD设计（历史/后续路径 `ownership-fd.md`，本检查点未包含）修复本阶段blocked SIGPIPE未保存pending的问题，并明确caught handler的拒绝路径。proc文本/Node是内联的，但resolve_target有fallible临时Vec，不能把本页原“零per-lookup分配”表述当实测结论；文本为程序族初始化时FramePool快照。原验证证据保留，最新行为以接手阶段为准。

2026-11-23。基于 RV64 用户浮点现场之后在 `run.364395ce` 与 `run.83675648` 中观测到的真实阻塞，补齐 `glibc` 动态链接器、`glibc _Fork`、`musl`/`glibc` LTP harness 初始化及单进程 POSIX 基础信号/资源/时钟兼容子集。

> 纠偏说明：先前回溯 `run.364395ce` 时曾将 `/musl/ltp/testcases/bin/exit01` 输出中的 `unsupported syscalls count=36 first=135 last=135` 误记为 `135 = rt_sigaction`。直接核对 `/usr/include/asm-generic/unistd.h` 与测试源码后确认：Linux asm-generic / RV64 ABI 中 `134 = __NR_rt_sigaction`，`135 = __NR_rt_sigprocmask`；原 `exit01` 退出前的 36 次告警系 `tst_sig` 相关路径调用 `rt_sigprocmask`（`135`）引发。

## 问题根因与设计取舍

1. **`glibc` 动态链接器 `cannot stat shared object: Invalid argument`**：
   - 反汇编官方镜像内 `ld-linux-riscv64-lp64d.so.1`（及对照 RV64 `fstat64` 实现）确认：动态链接器先 `openat` 打开 `/lib/libc.so.6`，再调用 `newfstatat(fd, "", &st, AT_EMPTY_PATH=0x1000)`。此前 `kernel/src/file.rs` 无条件拒绝对非零空路径 flags 调用或将空字符串按普通路径 lookup 返回 `-ENOENT`/`-EINVAL`。
   - **取舍**：在 [file.rs](../../kernel/src/file.rs) 中统一由 `read_user_path` / `resolve_path` / `stat_target` / `write_stat` 处理 `newfstatat`（`79`）：支持 `flags == AT_EMPTY_PATH`（`0x1000`）对已打开 FD（或 `AT_FDCWD=-100` 且 `path == ""` 时的当前工作目录 `cwd`）执行 `metadata()` 与完整 128B RV64 `struct stat` 写回；不再放宽其他未支持 flags。

2. **只读 `/proc/meminfo`（[procfs.rs](../../kernel/src/fs/procfs.rs)）**：
   - LTP `tst_memutils` 启动时读取 `/proc/meminfo` 获取可用物理内存，否则直接 `TBROK: ENOENT`。
   - **设计**：引入只读合成覆盖层 `ReadOnlyProc` 挂接在 `user_elf::run_bytes` 外层（`filesystem` 之上），仅合成 `/proc` 与 `/proc/meminfo`。初始化时根据 `FramePool::total_frames() * 4` 与 `free_frames() * 4`（KiB）在 256 字节栈缓冲区 `MEMINFO_BUF_LEN` 格式化标准字段（`MemTotal`、`MemFree`、`MemAvailable` 与零占位 `Buffers`/`Cached`/`SwapTotal`/`SwapFree`），分配独立匿名设备次号 `PROC_DEVICE_MINOR = (1 << 20) - 1`。
   - **关键不变量**：`file.rs` 的 `read()` 按 `metadata.size.saturating_sub(offset)` 截断读取长度；若效仿真实 Linux `procfs` 报告 `st_size = 0` 会导致用户态 `read()` 立即读到 EOF。因此 `ReadOnlyProc` 对 `/proc/meminfo` 如实报告 `meminfo_len as u64`，实现零 per-lookup 堆分配且保持 `open`/`fstat`/`read` 一致；任何在 `/proc` 下的创建/写入/截断/删除路径（含 `.`/`..` 逐分量规约并防溢出到 lower）均返回 `FsError::ReadOnly`（`-EROFS`）。

3. **信号掩码与动作表（[signal.rs](../../kernel/src/task/signal.rs)）**：
   - 每个单线程进程拥有 `SignalState { mask: u64, actions: Option<Box<[SigAction; 64]>> }`（无非默认处理器时不分配堆表，`clear()` 在变成 `Zombie` 前释放，确保每进程及整个家族堆回收平衡）。
   - RV64 内核 ABI `struct sigaction` 为 `24` 字节（`handler: u64`、`flags: u64`、`mask: u64`，无 `sa_restorer`），经 RV64 glibc `__libc_sigaction` 与 `SIGSET_BYTES=8` 核对；仅接受 `sigsetsize == 8`、`signum in 1..=64`，`SIGKILL=9`/`SIGSTOP=19` 禁止捕获或屏蔽。
   - **事务性与 `fork` 语义**：先读入/校验写指针（`check_writable`）再更新内核状态，避免 `EFAULT` 后留下半修改状态。`fork_copy()` 继承父进程当前掩码与动作表；对 `pipe` 写端无读端场景，`SIGPIPE=13` 若设置为 `SIG_IGN` 或在掩码中阻塞，则返回 `-EPIPE`（`-32`），否则保持默认终止语义 `UserEnd::Signaled(13)`。
   - **边界**：当前不交付异步用户态信号处理器（无 `rt_sigreturn` 帧与信号投递栈），仅维护精确登记/查询、`SIG_IGN`/阻塞判定与默认致命信号语义。

4. **宿主亲和性、终端检测、时钟与资源上限**：
   - `123 = sched_getaffinity`：经 `ThreadRequest` 派发，返回单 hart 掩码 `1u64`（`8` 字节，写回返回值 `8`），校验 `cpusetsize >= 8` 与用户写区。
   - `29 = ioctl`：合法打开 FD 返回 `-ENOTTY`（`-25`），无效 FD 返回 `-EBADF`（`-9`），满足 `isatty()` 与 stdio/pipe 探测约定。
   - `113 = clock_gettime`：复用 [time.rs](../../kernel/src/time.rs) 的 `Timebase::now_timespec_signed()`，支持时钟 ID `0 | 1 | 4 | 5 | 6 | 7`（单调/实时及粗粒度变体均源自同一内核启动后单调时基），输出 16 字节 `timespec`；未支持的时钟 ID 返回 `-EINVAL`（`-22`）。
   - `261 = prlimit64`：经 `ThreadRequest` 校验目标存活 PID（`0` 或自身 PID，以及同进程组非 Zombie 存活子/父 PID；否则 `-ESRCH=-3`），按内核真实有界常量报告当前资源上限（`RLIMIT_DATA=2` 对应 `MAX_HEAP_BYTES`、`RLIMIT_STACK=3` 对应 `USER_STACK_BYTES`、`4|8` 为 `0`、`RLIMIT_NPROC=6` 为 `MAX_LIVE_PROCESSES`、`RLIMIT_NOFILE=7` 为 `MAX_FDS`、`RLIMIT_AS=9` 为 `USER_VA_END - USER_VA_START`，其余 `0|1|5|10..=15` 为 `u64::MAX`），校验 `cur <= max`（否则 `-22`），拒绝对真实配额的改动请求（`-1` `-EPERM`）而允许未改值的查询-回设组合。

5. **`clone` TID 标志与 `writable-root` 启动 `/tmp`**：
   - 对照官方原盘 `/glibc/lib/libc.so.6` 中 `_Fork@@GLIBC_2.34` 实证：glibc `fork()` 发出 `SYS_clone`（`220`），参数 `flags = CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD = 0x0120_0011`，并将 TLS 内 TID 槽位传入 `a4`（`child_tid`）。
   - [syscall.rs](../../kernel/src/syscall.rs) 与 [process.rs](../../kernel/src/process.rs) 在保持无 `CLONE_VM` 独立地址空间语义的前提下，开放 `(flags & !ALLOWED_FORK_TID_FLAGS) == CLONE_SIGCHLD`（`ALLOWED_FORK_TID_FLAGS = CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID`）：
     - 复制地址空间前先验证 `CLONE_PARENT_SETTID` 的 `parent_tid` 可写；
     - `table.spawn()` 取得新 `identity` 后，先在子空间写 `child_tid`（若 `CLONE_CHILD_SETTID`）并在父空间写 `parent_tid`；若任一失败，立即调用 `self.table.exit(identity.pid())` 并释放已克隆 `space`/`files`/`signals`，返回 `-14`（`-EFAULT`），确保零 PID/帧泄漏；
     - 若设置 `CLONE_CHILD_CLEARTID`，调用子任务 `thread.set_tid_address(child_tid)`（沿用已有单 mm 独占语义）。
   - 官方 `official-rv.img` 根目录仅含 `/lost+found`、`/glibc`、`/musl` 而无 `/tmp`。在启用 `writable-root`（不含 `writable-tmp`）的 [disk_suite.rs](../../kernel/src/disk_suite.rs) 中，于 `RootState` 初始化时检查 `overlay.lookup(b"/tmp")`：仅当返回 `FsError::NotFound` 时在 RAM 覆盖层创建 `0o1777` `/tmp` 目录，从而既不修改只读 ext4 原盘，也不影响 `writable-tmp` 及跨程序 `RootState` 最终全堆回收审计。

## 关键限制（显式未宣称）

- 未实现异步用户态信号处理与 `rt_sigreturn`，未实现 `CLONE_VM` 共享地址空间线程、`futex` 等待队列或 `execve`。
- 未实现 `getgid`/`getegid`（`176`/`177`）、`fchownat`（`54`）、`fcntl`（`25`）与 `getrandom`（`278`）；当前 LTP `getpid01`/`getppid01` 仍在这层阻塞。
- 未改变 `basic` 剩余 7 项缺口（`execve`/`getppid`/`mount`/`munmap`/`times`/`umount` 及 `MAP_SHARED` `mmap` fault），也未新增 `loongarch64` 用户态或 FPU 支持。
