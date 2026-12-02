# 阶段记录：POSIX/Linux ABI 基座夯实与默认 LTP 扩充至 460 例（2026-12-01）

## 1. 问题与目标

在 `713b40b`（官网实测 `1937.23`，Basic `102×4 = 408` 满分）基线上，本阶段以「夯实双架构（RV64 + LA64）系统基座与 Linux ABI 兼容性」为主线，推进四项目标：

1. 短查唯一零分项（LA64 musl `cyclictest` 报 `unable to get scheduler parameters`）；
2. 基于只读官方双盘（复用 `run.OUXVQt2c`）对尚未纳入默认计划的 LTP ELF 摸底与按缺口聚类；
3. 按真实 Linux/POSIX 语义分批补齐高频通用子系统，将默认 LTP 从 `178` 例（`836 / 838 / 830 / 838`）推进至四列均 **`>= 2500`** `Summary: passed`，同时保证双架构整盘运行时长不触碰 `3600 s` 上限；
4. 在同一未提交源码上完成本地全检与四步串行服务器验收，并同步沉淀工程文档（不擅自执行 `git commit`/`git push`）。

## 2. 阶段 1：LA64 musl `cyclictest` 零分根因实证

对只读官方原盘（`run.OUXVQt2c`）中 RV64 与 LA64 的 `/musl/cyclictest` 及 LA64 `/musl/lib/libc.so` 执行反汇编核查，确认零分并非内核缺陷：

- **RV64 `/musl/cyclictest`**：静态链接，直接发起真实的 `sched_getparam(121)` / `sched_getscheduler(120)` 系统调用。
- **LA64 `/musl/cyclictest`**：动态链接至 `/lib64/ld-musl-loongarch-lp64d.so.1`（`/musl/lib/libc.so`）；该库中 `<sched_getparam>`（`0x544e0`）与 `<sched_getscheduler>`（`0x54500`）函数体均无条件执行 `li.w $a0, -38; bl <__syscall_ret>; ret`（即用户态直接返回 `-ENOSYS`），全程未触发 `syscall 0`。
- **结论**：属官方原盘 LA64 musl `libc.so` 上游存根限制，内核无需亦不应做针对性绕过。

## 3. 阶段 2–3：LTP 全盘摸底与按子系统迭代实现

基于官方四目录公共 LTP 盘点（排除脚本、fuzzer 如 `crash01`/`crash02` 及不可适用硬件/命名空间测例），先经 5 轮零改动筛查（`run.C8ecHOrr`、`run.aOV5XW9Q`、`run.muyR1P0i`、`run.RdqYpk5G`、`run.7opWqXn0`）锁定 95 个零改动四列全过测例，再按高性价比缺失子系统分 4 批推进：

### Batch 1（凭证、主机名、进程控制与 `/proc` 扩展；`run.d7stI3JS` +67 例 / +261 列）
- `kernel/src/boot_plan.rs`：扩展 `MAX_BYTES`（`32768 -> 65536`）与 `MAX_SELECTED`（`256 -> 1024`）。
- `kernel/src/disk_suite.rs`：下层 ext4 缺失时在 RAMFS 覆盖层预置 `/etc`、`/etc/passwd`（`root`/`daemon`/`bin`/`nobody`）与 `/etc/group`；同步在 `kernel/src/fs/overlay.rs` 将帧后端 `data_capacity` 增补 `8 KiB`（`96 MiB + 8 KiB`），保持用户态完整 `96 MiB` 配额不回退。
- `kernel/src/task/cred.rs`（新增，含宿主单测）与 `kernel/src/task/mod.rs`：实现每进程 `Credentials`（`ruid`/`euid`/`suid`/`fsuid`、`rgid`/`egid`/`sgid`/`fsgid`、最多 64 个辅助组）及全部 16 个凭证系统调用。
- `kernel/src/uname.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`、`kernel/src/fs/procfs.rs`：实现 `sethostname(161)`/`setdomainname(162)`（按顶层 ELF 重置）、`fchdir(50)`、`posix_fadvise64(223)`、`waitid(95)`（128 B `siginfo_t`）、`prctl(167)`（`PR_SET/GET_NAME`、`PDEATHSIG`、`DUMPABLE`、`TIMERSLACK`、`CHILD_SUBREAPER`、`NO_NEW_PRIVS`）、`getpriority(141)`/`setpriority(140)`、`sched_rr_get_interval(127)`，以及 `/proc/<pid>/status`、`/proc/sys/kernel/tainted`、`/proc/sys/fs/pipe-max-size`。

### Batch 2a–2c（事件/定时器/epoll I/O、SysV IPC、POSIX/OFD 记录锁；`run.4ben31AC` +28 例 / +337 列，`run.D1r6dDtj` +23 新例 / +108 列）
- `kernel/src/event_io.rs`（新增）与 `kernel/src/file.rs`、`kernel/src/poll.rs`、`kernel/src/process.rs`：实现 `eventfd2(19)`、`epoll_create1(20)`、`epoll_ctl(21)`、`epoll_pwait(22)`、`epoll_pwait2(441)`、`timerfd_create(85)`/`timerfd_settime(86)`/`timerfd_gettime(87)`、`flock(32)`、`mincore(232)`、`sigaltstack(132)`、`faccessat2(439)`、`fchmodat2(452)`。
- `kernel/src/sysv_ipc.rs`（新增，含宿主单测）：实现进程家族作用域的 SysV 消息队列（`msgget(186)`/`msgctl(187)`/`msgrcv(188)`/`msgsnd(189)`，含 `MSG_COPY`）与信号量（`semget(190)`/`semctl(191)`/`semtimedop(192)`/`semop(193)`），统一采用 `wall_clock::now()` 时间戳、`ipc_access` 权限校验与 `State::IpcWaiting` 阻塞/唤醒。
- `kernel/src/flock.rs`（新增，含宿主单测）：实现 POSIX（`F_GETLK`/`F_SETLK`/`F_SETLKW`）与 OFD（`F_OFD_*`）字节区间记录锁并在 `close(57)` 与进程退出时释放；`syscall.rs` 补充 `CLOCK_PROCESS_CPUTIME_ID (2)` 与 `CLOCK_THREAD_CPUTIME_ID (3)`。

### Batch 3a–3d（信号挂起/待决、VFS 软硬链接与命名 FIFO、UNIX DAC 权限与全量默认致命信号；`run.GM1JJ4tg` +8 例、`run.Lrb9zDGG` +25 例 / +90 列、`run.1RUjEHJC` +24 例 / +492 列、`run.YZP1OEFa` +6 例 / +48 列）
- `kernel/src/process.rs`、`kernel/src/syscall.rs`、`kernel/src/task/signal.rs`：实现 `rt_sigsuspend(133)`（`State::SignalSuspending { saved_mask }`，信号帧恢复旧掩码并返回 `-EINTR`）、`rt_sigpending(136)`、全量标准默认致命信号（`is_default_fatal` 覆盖 `1..=64` 除停止/忽略信号外全部默认终止信号，解锁 `waitpid01` +126/列）。
- `kernel/src/fs/ramfs.rs`、`kernel/src/fs/vfs.rs`、`kernel/src/fs/overlay.rs`、`kernel/src/fs/procfs.rs`、`kernel/src/fs/ext4_ro.rs`、`kernel/src/pipe.rs`、`kernel/src/file.rs`：
  - RAMFS 新增 `Kind::Symlink`、`Kind::Fifo` 与 `link_count: Cell<u32>` 引用计数（含宿主单测 `symlink_hard_link_and_fifo_semantics`）；
  - `RootOverlay` 与 `ReadOnlyProc` 支持最多 40 层符号链接解析（超限返回 `FsError::Loop` -> `-ELOOP`）、`lookup_nofollow`、`AT_SYMLINK_NOFOLLOW`、`O_NOFOLLOW`、`symlinkat(36)`、`linkat(37)`、`mknodat(33)`（常规文件与基于 `FifoChannel` 的命名 FIFO）与真实 `readlinkat(78)`；
  - `Files` 接入 `FsCred`、`dac_allows` 与父目录搜索/写权限校验 `check_path_access`，创建节点按 `fsuid`/`fsgid` 标记归属（解锁 `access01` +199/列、`stat01*`/`lstat02*`/`stat03*`/`link04`/`faccessat202`/`open08` 等）。
- `kernel/src/itimer.rs`、`kernel/src/membarrier.rs`、`kernel/src/process.rs`、`kernel/src/syscall.rs`：支持 `ITIMER_VIRTUAL(1)`/`ITIMER_PROF(2)` 与周期重载、`MEMBARRIER_CMD_GLOBAL(1)`（同步更新 `tests/user/pthread_clone.c`）、`SCHED_DEADLINE(6)`、`default_timerslack_ns` `fork` 继承、`SYS_PERSONALITY(92)` 与 `RLIMIT_FSIZE(1)` 调整（`RLIMIT_CORE(4)` 因内核不生成 core 文件保持只读 `{0, 0}`）。

### 默认启动计划集成
- 将基线 `178` 例 + 新筛四列全过 `282` 例 = **`460` 个 LTP ELF** 写入 `config/boot-plan.conf`（14,950 B）、`config/boot-plan-la.conf`（15,591 B，保留 `ltp-glibc` 的 `LD_LIBRARY_PATH=/glibc/lib`）与 `scripts/check-default-entry.py`（逐例校验 `RUN`/`FAIL..:0`/`Summary: passed > 0`、`failed = broken = 0`、`unsupported = 0`）。

## 4. 双架构差异

- RV64 与 LA64 共用全部内核子系统与 460 例 LTP 列表；LA64 `ltp-glibc` 组继续保留 `LD_LIBRARY_PATH=/glibc/lib` 以满足动态链接库定位。
- 四列 `Summary: passed` 中 LA64 musl（`2539`）较 RV64 musl（`2554`）与双架构 glibc（`2557`）略少 15–18 项，源自原盘部分测例在 LA64 musl 上因 libc/体系结构特性产生额外 `TCONF`（`skipped = 72` vs `61/62`），四列均 `failed = broken = warnings = 0`。

## 5. 实际验证证据（未提交工作树，基线 `HEAD = 713b40b`）

### 本地全检
- `make check`（`rustfmt --check` + **348/348** 宿主单测 + 双架构默认 Clippy `-D warnings`）：通过；
- 双架构 `contest` Clippy (`-D warnings`)：通过；
- `python3 -m unittest discover -s tests/regression -v`：**29/29 OK**；
- `make all`：构建 `kernel-rv`、`kernel-la`、`disk.img`、`disk-la.img` 通过。

### 服务器同一源码四步串行验收（`run.OUXVQt2c` 只读原盘，单核 1 GiB，最多 16 宿主逻辑 CPU，带 `</dev/null`）
四轮服务器验收构建的默认内核产物**逐字节完全一致**：
- `kernel-rv` SHA-256: `75ce90c56eabe7f2b72fdec3185c8db0b3abb3da71b81440fb6a7305174b368a`
- `kernel-la` SHA-256: `7dd673dbf9872ecc1aa2c93ebbbfde9f7eedf7d4e382e6783dbfd6bea2726b2f`

| 序号 | 验收项 | Run ID | 状态 | 核心结果 |
| --- | --- | --- | --- | --- |
| 1/4 | `pthread-check` | `run.aOqmfuSR` | `0` | 348 单测 + 双架构 Clippy + `pthread`/`thread`/`proc-stat`/`fd`/`nofile`/`pipe` 全探针双架构通过 |
| 2/4 | `contest-check` | `run.0hET5tJ1` | `0` | `CONTEST BOOT OK`（最小盘/空盘/无盘/双架构比赛盘） |
| 3/4 | `aux-disk-check run.OUXVQt2c` | `run.eHAvqGNl` | `0` | `AUX DISK CHECK COMPLETE`（双架构 `basic` `mount`/`umount` 全过，102/102 能力保持） |
| 4/4 | `default-entry-check run.OUXVQt2c` | `run.wKxNe4xb` | `0` | RV64 **24/24**（`2948 s`，1006 ELF，`ltp-musl` **2554** / `ltp-glibc` **2557**）；LA64 **24/24**（`3428 s`，1006 ELF，`ltp-musl` **2539** / `ltp-glibc` **2557**）；四组 LTP 全部 `failed=broken=warnings=0`、`unsupported=0`；帧与根堆均 `balanced=true`；只读双盘前后 SHA-256 逐字节一致 |

（完整串口与 JSON 摘要留存于 `logs/remote/run.wKxNe4xb/logs/default-entry.RHIc42mx/`；中间失败与排障过程详见 [docs/debug-log.md](../debug-log.md)。）

## 6. 已知限制与后续工作

- 以上全部结果为本地与指定服务器实测验证证据，不等同于比赛平台正式得分；本阶段尚未执行 `git commit` 或 `git push`，等待用户审阅并明确授权。
- LA64 整盘 `default-entry-check` 当前耗时 `3428 s`（距 3600 s 上限余量 172 s），主要耗时仍在 `lmbench`（两段合计 ~1600+ s）；若后续继续扩充 LTP 至 3500+/列，建议同步优化 `fork`/页表热路径或评估 `lmbench` 耗时余量。
- 尚未支持的内核特性包括 `core dump` 文件落盘（`RLIMIT_CORE` 保持 `{0, 0}`）、扩展属性 `*xattr`、内核模块加载、完整网络命名空间/路由协议栈及异步 AIO/io_uring。
