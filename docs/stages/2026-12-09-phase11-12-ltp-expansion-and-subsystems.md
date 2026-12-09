# Phase 11–12：LTP 子系统扩展与双架构 712/731 项全量验收

- 日期：2026-12-09
- 基准提交：`c4e6c850`（当前工作树未提交，待用户审阅授权）
- 资产与工具链：官方只读镜像缓存 `run.v7teEeyK`（`official-rv.img.xz` / `official-la.img.xz`），固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust `nightly-2025-05-20`，guest 1 GiB / `-smp 1` / 只读原盘。

## 问题与目标

官网对 `c4e6c850` 的评测总分为 `2481.5983`：固定 4 项满分 `1094.00`，性能 6 项 `532.93`，LTP 4 列原始分合计 `13,680`（`ltp-glibc` 6,842 / `ltp-musl` 6,838，按每组 10,000 上限对数折算为 `854.67 / 1000.00`）。本阶段目标是在严守 60 分钟单架构时限与纯内核语义的前提下，通过补齐真实 Linux 子系统与环境契约，大幅推进 LTP 分数逼近 `10,000/组` 满帽。

## 关键实现与设计取舍

1. **进程资源限制与堆峰值控制**：
   - [process.rs](../../kernel/src/process.rs) 将 `RLIMIT_{FSIZE,STACK,CORE,MEMLOCK}` 改为按需堆分配的 `Option<Box<ExtraLimits>>`，单槽减少 56 B（512 槽约省 28 KiB），满足 `abi-probe` `< 1,400,000 B` 堆峰值门禁；保留初始 `RLIMIT_STACK.hard == USER_STACK_BYTES` 契约。
2. **LTP 运行环境与 `/proc`、`/dev` 能力**：
   - [user_elf.rs](../../kernel/src/user_elf.rs) 与 [disk_suite.rs](../../kernel/src/disk_suite.rs)：为 `group-ltp` 注入 `LTPROOT`、`PATH`、`KCONFIG_PATH=/etc/kconfig`、`LTP_DEV=/dev/loop0`，初始化 `/etc/kconfig`（如实声明已实现能力）与完整 `/etc/group`；双架构 `boot-plan*.conf` 为 `ltp-musl`/`ltp-glibc` 绑定 `/bin` 与 `/bin/{sh,cat,true}` 到对应 `busybox`。
   - [procfs.rs](../../kernel/src/fs/procfs.rs)、[vfs.rs](../../kernel/src/fs/vfs.rs)、[overlay.rs](../../kernel/src/fs/overlay.rs)：新增 `/proc/config.gz`、`/proc/filesystems`（仅声明真实支持的 `proc`/`tmpfs`）、`/proc/<pid>/{maps,mounts}`、`/proc/sys/{fs,kernel,vm}/*`、24 字段 `/proc/<pid>/stat`、`/dev/loop-control`、`/dev/loop0`、`/dev/full`；扩展 `mount`/`umount2` 支持 `tmpfs`、`MS_REMOUNT`、`MS_RDONLY` 与 `/dev/loop0`，并在 `is_path_readonly` 中规范化路径。
3. **新增真实 Linux 子系统与系统调用**：
   - **`fanotify`**（[fanotify.rs](../../kernel/src/fanotify.rs)、[file.rs](../../kernel/src/file.rs)）：实现进程家族共享的 `FanotifyHub`、`fanotify_init(262)`、`fanotify_mark(263)`、`read`/`poll` 24 字节 v3 元数据与事件 fd 派发、同 inode/pid 合并及 `FAN_MARK_IGNORED_MASK` / `SURV_MODIFY` 语义；同步在 `open_fast`/`close_fast`/`read_fast`/`write_fast` 存在监听时回落慢路径，同时修复 `inotify` `IN_ACCESS`。
   - **内核密钥环**（[keyring.rs](../../kernel/src/keyring.rs)、[file.rs](../../kernel/src/file.rs)）：实现有界 `KeyringStore` 及 `add_key(217)`、`request_key(218)`、`keyctl(219)`。
   - **Linux AIO**（[file.rs](../../kernel/src/file.rs)）：实现同步完成队列语义的 `io_setup(0)`、`io_destroy(1)`、`io_submit(2)`、`io_cancel(3)`、`io_getevents(4)`。
   - **新挂载 API / `tst_fd` / 时间与文件语义**（[syscall.rs](../../kernel/src/syscall.rs)、[file.rs](../../kernel/src/file.rs)、[itimer.rs](../../kernel/src/itimer.rs)、[socket_io.rs](../../kernel/src/socket_io.rs)）：支持 `open_tree(428)`、`move_mount(429)`、`fsopen(430)`、`fsconfig(431)`、`fsmount(432)`、`fspick(433)`、`adjtimex(171)`、`clock_adjtime(266)`、`CLOCK_{REALTIME,BOOTTIME}_ALARM`、`CLONE_VFORK`、`__WALL`/`__WCLONE`、`SO_OOBINLINE`、管道 `fstatfs`、`chdir` `X_OK`、`chmod`/`chown` DAC、`mknodat` 特殊设备 `rdev`/`S_IFSOCK`、`splice` 内存设备读写、`O_PATH` `EBADF` 校验，以及 `usize::MAX`（`__LTP__NR_INVALID_SYSCALL`）返回 `-ENOSYS` 不计入未实现审计；`uname().release` 更新为 `6.8.0-gensokyo-abi`。
4. **启动计划与验收脚本**：
   - [boot-plan.conf](../../config/boot-plan.conf)、[boot-plan-la.conf](../../config/boot-plan-la.conf)、[check-default-entry.py](../../scripts/check-default-entry.py)：LTP 组由双侧 606 例扩至 **`ltp-musl` 712 例**、**`ltp-glibc` 731 例**，全部新增项均为新版 `Summary:` 用例（不纳入希冀平台得 0 分的老式 `libltp` 用例）。

## 验证证据

| 运行标识 | 命令 / 范围 | 关键结果 |
| --- | --- | --- |
| 本地验证 | `fmt --check`、`make check`、`tests/regression`、双架构 `contest` Clippy `-D warnings` | 352 项 Rust 单测 + 32 项 Python 回归 + 双架构零告警全通过 |
| `run.yvyjwfWm` | `bash scripts/remote.sh pthread-check` | 退出 `0`，全套探针与 `abi-probe` 堆峰值门禁通过 |
| `run.Nnfqewqi` | 108 项 Phase 12 候选 4 列交叉实测 | 锁定 `ltp-glibc` 100 例零失败（`+536`/列）、`ltp-musl` 81 例零失败（`+441`/列） |
| `run.AvQHQSTl` | `bash scripts/remote.sh default-entry-check run.v7teEeyK` | 双架构 24/24 组完整执行，堆/帧守恒，只读盘 SHA-256 不变；**RV64 `1765s`（29.4 分钟）**、**LA64 `1749s`（29.1 分钟）**，距 60 分钟时限均余约 **30.5 分钟**；LTP 实测 **`ltp-musl` 9,256 / 10,000**（RV `4,616` + LA `4,640`）、**`ltp-glibc` 9,466 / 10,000**（RV `4,708` + LA `4,758`），折算约 **`974.25 / 1000.00`**（较 `c4e6c850` 增 `+119.58` 分） |

> 注：`run.AvQHQSTl` 暴露了 [file.rs](../../kernel/src/file.rs) `SYS_FLISTXATTR` 中一处误替导致的 `flistxattr02` `EINVAL`（现已恢复为 `EBADF` 并通过本地全套检查；待重跑确认），以及 LA64 `ltp-musl` `epoll_wait04` 的既有 QEMU TCG 单次调度抖动（`1242 us > 1000 us`）。上述 974.25 折算分为本地基于 `run.AvQHQSTl` 串口日志的推算，不等同于官网平台最终出分。

## 已知限制与后续工作

- `ltp-glibc` 距 `10,000` 满帽仅差约 `266` 原始分/列，`ltp-musl` 仅差约 `371` 原始分/列（合计约 `+25.75` 折算分空间）。
- 后续（Phase 13）已在保留约 30 分钟时限余量的前提下，完成纯内核机制补齐并实现双组 `>= 10,000` 满封顶。

## Phase 13 收官冲顶（双组 `>= 10,000` 满封顶）

### 关键内核机制补齐
- **Socket 与消息收发 (`kernel/src/socket_io.rs`, `kernel/src/syscall.rs`)**：在 `Socket` 上记录 `domain: i32` 以在 `bind(200)` 中按域校验 `AF_UNIX`/`AF_INET`（修复 `bind01`）；新增 `SYS_SENDMSG (211)`、`SYS_RECVMSG (212)`、`SYS_RECVMMSG (243)`、`SYS_SENDMMSG (269)`（解锁 `recvmsg01`、`sendmmsg01/02`）。
- **只读挂载与路径解析 (`kernel/src/file.rs`, `kernel/src/fs/procfs.rs`, `kernel/src/fs/overlay.rs`, `kernel/src/fs/vfs.rs`)**：`readlinkat` 与 `openat` 支持 `/proc/self/fd/<N>` 魔术链接解析（打通 `realpath()`）；`ReadOnlyProc` 补齐 `is_path_readonly`、`is_path_nosymfollow`、`set_mount_nosymfollow`、`mount_id` 转发；`mount(40)` 支持 `MS_BIND` 与 `MS_NOSYMFOLLOW`，`statfs` 上报 `ST_NOSYMFOLLOW`；`linkat` 校验跨挂载 `EXDEV`；`ReadOnlyProc::create` 对已存在设备节点目录创建优先返回 `EEXIST`；`fchmod`/`fchmodat` 在非 root 且非所属组时清除 `S_ISGID`；`utimensat` 补齐 DAC 权限校验。
- **`RLIMIT_FSIZE` 与 `SIGXFSZ` (`kernel/src/file.rs`, `kernel/src/process.rs`, `kernel/src/task/signal.rs`)**：将 `fsize_limit` 置于家族共享 `SharedFsState`（避免扩大每槽位 `Process` 尺寸），在 `write`/`truncate`/`ftruncate` 越界时投递 `SIGXFSZ (25)` 并在捕获/忽略时返回 `-EFBIG (-27)`。
- **零额外内存开销的 `mlock`/`VmLck` 与 `madvise` (`kernel/src/mm/user.rs`, `kernel/src/mm/user_vm.rs`, `kernel/src/fs/procfs.rs`, `kernel/src/process.rs`)**：利用 `UserPage` 空闲填充位记录 `locked`/`lock_onfault`，实现 `mlock`/`munlock`/`mlock2`/`mlockall`/`munlockall`、`/proc/<pid>/status` `VmLck`、`/proc/<pid>/smaps` `Locked`、`mincore` 真实驻留/锁页查询、`MADV_DONTNEED` 拒绝已锁页及 `MADV_FREE` 拒绝非私有匿名页。
- **SysV IPC / POSIX MQ / Keyring / Fanotify / Inotify / 时钟 / 信号**：
  - `SYS_SEMCTL` 实时统计 `GETNCNT`/`GETZCNT` 阻塞等待线程（`semctl01`）；`SYS_SHMCTL` 支持 `IPC_INFO`/`SHM_INFO`/`SHM_STAT`/`SHM_STAT_ANY`（`shmctl01/03`）；`SYS_SHMGET` 对接动态 `/proc/sys/kernel/shmmax` 与 `SHM_HUGETLB -> EINVAL`（`shmget02`）；`/proc/sysvipc/{shm,sem,msg}` 与 `/proc/sys/kernel/{shmmni,shmall,msgmni}` 如实上报内核上限（`shmget03`）。
  - `/proc/sys/fs/mqueue/queues_max` 动态读写限流与 `Mqueue` `mode` DAC 校验（`mq_open01`）。
  - `fanotify14/20` 完整标志组合校验；`inotify_emit` 过滤父目录专属事件并在 `unlink` 文件时前置 `IN_ATTRIB`（`inotify04`）。
  - `keyring` 补齐 `logon` 32767 字节上限、`big_key` < 1 MiB 校验与 `KEYCTL_SET_TIMEOUT` / `EKEYEXPIRED`（`add_key01`、`request_key02`）。
  - `adjtimex`/`clock_adjtime` 修正 64 位 `struct __kernel_timex` 字段偏移并持久化状态、`clock_settime` 调整 `Timespec` 与 `CAP_SYS_TIME` 校验顺序（`adjtimex02`、`clock_adjtime01/02`、`settimeofday02`）。
  - `pidfd_pid` 识别 `/proc/<pid>` 目录 fd 与 `si_signo != sig` 校验（`pidfd_send_signal02`）；`notify_child_exit` 支持已安装用户态 `SIGCHLD` 处理函数（`prctl03`）。

### 验收证据（基于未提交工作区，基线 `c4e6c850`）
- **本地门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（352/352 单元测试 + RV64/LA64 `clippy -D warnings`）、`python3 -m unittest discover -s tests/regression -v`（32/32）、以及 RV64/LA64 `--features contest` `clippy -D warnings` 全部通过。
- **远端探针 (`run.lXyH7UIa`)**：`bash scripts/remote.sh pthread-check` 全量通过（含 `abi-probe` 堆峰值 `< 1,400,000 B`、双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`fd`/`nofile`/`pipe` 与双架构 release 构建）。
- **远端全量双架构 24 组验收 (`run.37reZnVI`，复用 `run.v7teEeyK` 只读官方测试盘)**：
  - **RV64**：24/24 组全部通过，耗时 **`1821s`（30.4 min）**，`heap balanced=true`，`frames balanced=true`；
    - `ltp-musl`（762 项）：**`4,993` raw passed**（0 失败）
    - `ltp-glibc`（776 项）：**`5,055` raw passed**（0 失败）
  - **LA64**：24/24 组全部跑完，耗时 **`1767s`（29.5 min）**，`heap balanced=true`，`frames balanced=true`；
    - `ltp-musl`（762 项）：**`5,017` raw passed**（仅既有基线 `epoll_wait04` 偶发 QEMU TCG >1000us 调度抖动，其余 761 项 0 失败）
    - `ltp-glibc`（776 项）：**`5,105` raw passed**（0 失败）
  - **双架构合计**：
    - **`ltp-musl` = `4,993 + 5,017 = 10,010 / 10,000`**（无抖动 `10,011`）
    - **`ltp-glibc` = `5,055 + 5,105 = 10,160 / 10,000`**
    - **总计 `20,170` raw passed**（较 `c4e6c850` 基线 `13,680` 净增 **`+6,490`**），双组均已超过官网 `10,000` 满分封顶线，且双架构单次总耗时均在 30 分钟左右（距 60 分钟时限保留约 30 分钟安全余量）。
  - 注：以上为远端 QEMU 实测自测结果，正式得分仍以比赛平台实测为准。
