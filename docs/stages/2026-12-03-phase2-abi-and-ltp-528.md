# 阶段记录：第二阶段 Linux/POSIX ABI 扩充与默认 LTP 增至 528 例（2026-12-03）

## 问题与目标

第一阶段（`df35f83`..`66b735e`，双架构 COW `fork` 与 I/O/管道/环回网络/调度热路径优化）已将双架构整盘耗时压降至 RV64 `2103 s` / LA64 `2230 s`，腾出 `1370–1497 s` 余量；同时官网实测（`logs/officer/LoongArch输出 (6).txt`）证实 LA64 性能与功能全面提升（`cyclictest` `4.01→5.40`、`iperf` `6.00/6.00→6.46/6.27`、`lmbench` `44.14/44.81→44.81/45.43`、`iozone` `21.22/21.34→21.61/21.43`、`ltp` `2556/2538→2557/2539`）。

本阶段目标：按真实 Linux/POSIX 语义补齐高频缺口子系统（全信号捕获与能力集、管道扩容与零拷贝数据搬运、`xattr`/`memfd`/`openat2`、POSIX 定时器与 `clock_settime`、`pidfd`/`signalfd4`/POSIX 消息队列），在双架构只读官方盘上四列实盘筛查并扩充默认 LTP 测例，同时保持整盘耗时远低于 `3600 s`、24/24 组零回归、帧堆 100% 守恒与原盘只读不变。

## 设计与关键实现

共新增 33 个 Linux 系统调用分发与底层子系统语义：

1. **全信号捕获、`WCOREDUMP`、`RLIMIT_CORE` 与 Linux 能力集（`kernel/src/task/cred.rs`、`kernel/src/task/signal.rs`、`kernel/src/process.rs`、`tests/user/abi-compat.c`）**
   - 在 `Credentials` 中新增 `CAP_FULL_SET`（`(1u64 << 41) - 1`）、`cap_effective`/`cap_permitted`/`cap_inheritable`/`keepcaps`、`sync_caps_after_uid_change`、`cap_set` 及宿主单测 `capability_set_and_uid_drop_rules`；实现 `SYS_CAPGET (90)`、`SYS_CAPSET (91)`（Linux v1/v2/v3 ABI）及 `PR_GET_KEEPCAPS (7)`/`PR_SET_KEEPCAPS (8)`。
   - 取消 `signal.rs` 原有 7 信号人工上限，使 `1..=64`（除 `SIGKILL`/`SIGSTOP`）均可安装用户处理器并在真实用户信号帧交付；放行默认忽略信号（`SIGCHLD`/`SIGCONT`/`SIGURG`/`SIGWINCH`）经 `kill`/`tkill`/`tgkill` 发送。
   - 支持可变 `RLIMIT_CORE`（默认 `{ soft: 0, hard: u64::MAX }`），在 `finish_process` 对核心转储类信号且 `core_limit.soft > 0` 时置位 `WCOREDUMP`（`0x80`）。
   - 同步更新 `tests/user/abi-compat.c` 的捕获 `SIGTERM` 断言以验证真实处理器交付。

2. **动态管道容量、`S_ISGID`、`splice`/`tee`/`vmsplice`/`copy_file_range`、`memfd_create`、`openat2`、12 项 `xattr` 与 `fcntl` 语义修正（`kernel/src/pipe.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`、`tests/user/proc-stat.c`）**
   - `Pipe` 改为动态 `capacity: Cell<usize>`（上限 `MAX_CAPACITY = 1 MiB`），实现 `F_SETPIPE_SZ (1031)`（含 `CAP_SYS_RESOURCE` 权限与在途数据检查，分别返回 `EPERM`/`EBUSY`）；更新 `tests/user/proc-stat.c` 校验 `8192→65536` 扩容。
   - 实现 `F_ADD_SEALS (1033)`/`F_GET_SEALS (1034)` 及 `ftruncate` 中的 `memfd_seals` 校验、`pipe2(O_DIRECT)`、`stamp_owner` 的父目录 `S_ISGID` 继承与权限保留、`SYS_VMSPLICE (75)`、`SYS_SPLICE (76)`、`SYS_TEE (77)`、`SYS_COPY_FILE_RANGE (285)`、`SYS_MEMFD_CREATE (279)`、`SYS_OPENAT2 (437)`、全套 12 个扩展属性系统调用（`SYS_SETXATTR (5)`..`SYS_FREMOVEXATTR (16)`，基于进程族共享 `XattrTable`）、`SYS_TRUNCATE` 的 DAC 写权限检查；未知 `fcntl` 命令返回 `-EINVAL (-22)`，记录锁优先执行 `struct flock` `copy_from_user`（`EFAULT`）早于 `lock_target_info`（`EBADF`）。

3. **POSIX 定时器与 `clock_settime`（`kernel/src/wall_clock.rs`、`kernel/src/itimer.rs`、`kernel/src/process.rs`）**
   - 新增 `wall_clock::set_realtime(Timespec)` 与 `SYS_CLOCK_SETTIME (112)`。
   - 新增惰性装箱 `PosixTimers`（`Option<Box<[Option<PosixTimer>; 32]>>`，未启用进程仅占 8 字节，避免 `MAX_LIVE_PROCESSES=512` 放大 `768 KiB` 根堆），支持 `CLOCK_REALTIME`/`MONOTONIC`/`PROCESS_CPUTIME_ID`/`THREAD_CPUTIME_ID`/`BOOTTIME`、`SIGEV_NONE`/`SIGEV_SIGNAL`/`SIGEV_THREAD_ID`、`TIMER_ABSTIME` 及周期溢出计数；接入 `fork` 重置、`execve` 清空、`run_family` 到期唤醒以及 `SYS_TIMER_CREATE (107)`..`SYS_TIMER_DELETE (111)`。

4. **`pidfd_*`、`signalfd4`、POSIX `mqueue`、`syslog` DAC 与 `/proc/<pid>/status` 扩展（`kernel/src/mqueue.rs`、`kernel/src/lib.rs`、`kernel/src/fd.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`、`kernel/src/console.rs`、`kernel/src/fs/procfs.rs`、`kernel/src/syscall.rs`）**
   - 新增 `kernel/src/mqueue.rs` 实现进程族作用域有界 POSIX 消息队列（`MqueueTable`、按优先级排序的 `VecDeque<Message>`、`MqAttr`、`poll_events`、`mq_open`/`mq_unlink`/`mq_timedsend`/`mq_timedreceive`/`mq_notify`/`mq_getsetattr`）及宿主单测 `priority_order_and_unlink_semantics`。
   - 新增 `Target::PidFd { pid, exited: Rc<Cell<bool>> }`、`SYS_PIDFD_OPEN (434)`、`SYS_PIDFD_SEND_SIGNAL (424)`、`SYS_PIDFD_GETFD (438)`（`fd::Table::duplicate_from_other_limited`）及 `waitid(P_PIDFD=3)`（支持 `PIDFD_NONBLOCK` -> `EAGAIN`）。
   - 新增 `Target::SignalFd(Rc<Cell<u64>>)`、`SYS_SIGNALFD4 (74)` 及 `service_file` `read()` 经 `take_signalfd_for` 交付 `signalfd_siginfo`。
   - 补齐 `SYS_SYSLOG (116)` 非 root `EPERM` 检查与 `/proc/<pid>/status` 的 `Uid:`/`Gid:`/`VmLck: 0 kB` 字段；全部 33 个新增系统调用接入 `kernel/src/syscall.rs`。

5. **四波只读原盘 LTP 筛查与接入（`config/boot-plan.conf`、`config/boot-plan-la.conf`、`scripts/check-default-entry.py`）**
   - 在服务器只读原盘 `run.OUXVQt2c` 上分四波完成双架构 × 双 libc 四列实盘筛查，全部要求 `exited=0`、`failed=broken=warnings=0`、`unsupported=0`：
     - Wave 1（`run.bvCulgZg`）：+18 例 / +93/列
     - Wave 2（`run.vHXOWyD5`）：+28 例 / +121/列
     - Wave 3（`run.q1JPHZEQ`）：+21 例 / +67/列
     - Wave 4（`run.zKcQkHc2`）：+1 例（`mq_timedreceive01`）/ +30/列
   - 合计新增 **+68 例**，默认 `ltp-musl`/`ltp-glibc` 由 **460 例**扩至 **528 例/组**，同步更新 `config/boot-plan.conf`、`config/boot-plan-la.conf`（保留 `ltp-glibc` 的 `LD_LIBRARY_PATH=/glibc/lib`）与 `scripts/check-default-entry.py`（`ADDED_LTP`）。

## 验证证据（未提交工作树，基于 `66b735e`）

- **本地门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（**351/351** 宿主单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、**29/29** Python 回归与 `make all` 全通过。
- **服务器串行验收（复用只读 `run.OUXVQt2c`，1 GiB 单核，<=16 宿主逻辑 CPU，带 `</dev/null`）**：
  1. `pthread-check`（`run.WGbkUyMb`，归档 `5c102e77...`）：退出码 `0`
  2. `contest-check`（`run.eNAj7O4m`，归档 `5c102e77...`）：退出码 `0`
  3. `aux-disk-check run.OUXVQt2c`（`run.XAp8mwuB`，归档 `5c102e77...`）：退出码 `0`
     *注：前三步与最终版本内核代码完全一致，之后仅修正了 `config/boot-plan-la.conf` 中 `ltp-glibc` 行的 `LD_LIBRARY_PATH=/glibc/lib`。*
  4. `default-entry-check run.OUXVQt2c`（`run.Kn8CEX0k`，日志 `logs/remote/run.Kn8CEX0k/logs/default-entry.HOtJDfnn`，`kernel-rv` `11df48d47a48c8f2bc250a83d396fe162f616d24ffae55c1746b6440c5142c19`，`kernel-la` `720ee9c1e76f509bc04a761d8a6f5f38f56d659758dcd6e53d8a1457fac4d219`）：退出码 `0`
     - **RV64**：**24/24 组 PASS**，耗时 **`1869 s`**（距 `3600 s` 余量 **`1731 s`**），`1142` ELF，`ltp-musl` **528/528 (`passed=2885`)**、`ltp-glibc` **528/528 (`passed=2888`)**，`failed=broken=warnings=0`，`frames=257250` 平衡，原盘 SHA-256 不变。
     - **LA64**：**24/24 组 PASS**，耗时 **`2303 s`**（距 `3600 s` 余量 **`1297 s`**），`1142` ELF，`ltp-musl` **528/528 (`passed=2870`)**、`ltp-glibc` **528/528 (`passed=2888`)**，`failed=broken=warnings=0`，`frames=257195` 平衡，原盘 SHA-256 不变。
     - **四列 LTP `Summary: passed` 合计**：**`11,531`**（较 `66b735e` 的 `10,207` **+1,324**，约为初始 `3,342` 基线的 **3.45×**）。

## 已知限制与后续工作

- 官网第六轮评测（`66b735e`，`logs/officer/Riscv输出 (6).txt`）中 RV64 在第 1–8 组（`basic`/`ltp`/`busybox`/`lua`）正常通过后第 9–24 组得分为 `0.0`；同一内核及本阶段内核在服务器连续三次完整 RV64 回归（`run.VFrWvvZv`、`run.jj2cs2wd`、`run.Kn8CEX0k`）均为 24/24 PASS，未复现确定性内核回归，倾向于官网 RV64 评测环境在 `lua-glibc` 之后中断，需在下次官网提交复验确认。
- 双架构仍留有 `1297–1731 s` 整盘时间余量；若继续推进第三阶段，可围绕 `inotify`、`mq_open01`/`mq_unlink01`/`mq_timedsend01` 边界、`mknod` 字符/块设备节点、`AF_UNIX` `SOCK_DGRAM` 与 `sendmmsg`/`recvmmsg` 继续扩容 LTP。
- 本阶段全部改动留在未提交工作树，待用户审阅并授权后再拆分提交或推送。
