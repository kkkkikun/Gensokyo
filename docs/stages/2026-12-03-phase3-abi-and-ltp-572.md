# 阶段记录：第三阶段作业控制信号、`inotify`/跨进程内存/调度 ABI 与默认 LTP 增至 572 例（2026-12-03）

## 问题与目标

第二阶段（`cc7351f`..`25c54d3`）官网实测得分 **`2339.21`**（较 `e03915b` 约 `2287` 净增 **+52 分**，双架构全套件无回退且无中途中断：`basic` 408、`busybox` 216、`cyclictest` 15.64、`iozone` 84.01、`iperf` 26.46、`libcbench` 123.31、`libctest` 434、`lmbench` 179.92、`ltp` **11,530**、`lua` 36、`netperf` 24.28）。

本阶段目标：基于全盘剩余失败簇分析，按真实 Linux/POSIX 语义补齐作业控制信号、`inotify`、`kcmp`/`process_vm_*`/`ioprio_*`/`sched_*attr`/`mlock2`/`close_range`/`getcpu`/`readahead`/`sync_file_range`、OFD `flock`、`epoll` 边缘触发、SysV SHM DAC 与 `SHM_LOCK`/`SHM_UNLOCK`、`AF_UNIX` `SOCK_DGRAM` 及 `/proc` 扩展；继续扩充四列零失败 LTP 测例，同时保持整盘耗时远低于 `3600 s`、24/24 全过、帧堆 100% 守恒与原盘只读不变。

## 设计与关键实现

共新增 16 个系统调用分发与底层子系统语义：

1. **作业控制信号、`WUNTRACED`/`WCONTINUED`、`child_subreaper` 与 `rt_sigqueueinfo`（`kernel/src/task/signal.rs`、`kernel/src/task/mod.rs`、`kernel/src/process.rs`、`kernel/src/syscall.rs`、`kernel/src/user.rs`、`kernel/src/arch/{riscv64,loongarch64}/trap.rs`）**
   - 放行 `SIGSTOP (19)`/`SIGTSTP (20)`/`SIGTTIN (21)`/`SIGTTOU (22)`/`SIGCONT (18)`，实现 `Process` 挂起态（`stopped_signal`/`stop_unreported`/`continued_unreported`），调度器跳过挂起进程线程；`wait4`/`waitid` 完整支持 `WUNTRACED`/`WSTOPPED`/`WCONTINUED`/`WNOWAIT`（`CLD_STOPPED=5`、`CLD_CONTINUED=6`）。
   - `finish_process` 向上遍历祖先寻找最近存活的 `child_subreaper` 并通过 `TaskTable::orphan_children_to` 收养孤儿进程。
   - 新增 `SYS_RT_SIGQUEUEINFO (138)`，并在 `SYS_PIDFD_GETFD` 中补齐 `PTRACE_MODE_ATTACH_REALCREDS` 权限校验。

2. **文件系统、`memfd` 写封存、OFD `flock`、`epoll` 边缘/单次触发、`inotify` 与 `/proc` 扩展（`kernel/src/inotify.rs`、`kernel/src/event_io.rs`、`kernel/src/mqueue.rs`、`kernel/src/file.rs`、`kernel/src/fs/procfs.rs`）**
   - 新增 `kernel/src/inotify.rs` 实现进程族作用域 `InotifyHub`/`InotifyInstance`（`SYS_INOTIFY_INIT1 (26)`/`ADD_WATCH (27)`/`RM_WATCH (28)`、`read`/`poll`/`ioctl(FIONREAD)`、VFS 变更事件广播及宿主单测 `watch_notify_read_and_rm_watch_ignored`）。
   - `write_file` 与 `mmap`（`MAP_SHARED | PROT_WRITE`）同步强制 `F_SEAL_WRITE`/`F_SEAL_GROW`；`SYS_FLOCK (32)` 接入 `LockTable` 的 `LockOwner::Ofd(ofd_id)` 真实阻塞/非阻塞锁；`fcntl(F_SETLK)` 提前校验 `l_type`/`l_whence` 返回 `-EINVAL`；`epoll` 实装 `EPOLLET` 与 `EPOLLONESHOT`；`getdents64` 对已删除目录返回 `-ENOENT`；`mknodat` 允许 root 创建设备节点；`mqueue` 按 `owner_uid` 强制 `mq_unlink` DAC 校验；`State::FileWaiting` 超时针对 `SYS_MQ_TIMEDSEND`/`SYS_MQ_TIMEDRECEIVE` 返回 `-ETIMEDOUT (-110)` 而非 `-EAGAIN`。
   - `/proc` 新增 `/proc/version`、`/proc/sys/fs/mqueue/queues_max`、`/proc/<pid>/comm`、`/proc/<pid>/task/<tid>/comm` 及 `/proc/1/stat` 初始化进程回退。

3. **Socket 与 SysV SHM 语义补全（`kernel/src/socket_io.rs`、`kernel/src/shm.rs`、`kernel/src/process.rs`）**
   - `socket(198)`/`socketpair(199)` 放行 `AF_UNIX` `SOCK_DGRAM` 并对齐 `EINVAL`/`EPROTONOSUPPORT`/`EOPNOTSUPP` 错误码优先级；`accept`/`accept4` 先判 UDP (`-EOPNOTSUPP`) 与监听态 (`-EINVAL`) 再校验用户地址；`getsockopt` 先校验 `optval` 可写 (`-EFAULT`) 并对未知协议层返回 `-EOPNOTSUPP`。
   - `ShmTable` 新增 `uid`/`gid`/`cuid`/`cgid` 与 DAC 权限校验（`shmget_with_cred`/`shmat_with_cred`/`shmctl_with_cred`），实装 `SHM_LOCK (11)`/`SHM_UNLOCK (12)` 与 `SHM_LOCKED (0o2000)` 状态位。

4. **新增高收益 Linux 系统调用与调度/凭证修正（`kernel/src/syscall.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`）**
   - 新增 `SYS_MLOCK2 (284)`、`SYS_GETCPU (168)`、`SYS_CLOSE_RANGE (436)`、`SYS_READAHEAD (213)`、`SYS_SYNC_FILE_RANGE (84)`、`SYS_IOPRIO_SET (30)`/`SYS_IOPRIO_GET (31)`、`SYS_SCHED_SETATTR (274)`/`SYS_SCHED_GETATTR (275)`、`SYS_KCMP (272)`、`SYS_PROCESS_VM_READV (270)`/`SYS_PROCESS_VM_WRITEV (271)`。
   - 修正 `sched_setscheduler`/`sched_setparam`/`sched_setaffinity` 参数与权限校验顺序、`setgroups` `EFAULT` 优先顺序及 `setpriority(PRIO_PROCESS, 1, ...)` 非 root 返回 `-EPERM`。

5. **两波只读原盘 LTP 筛查与接入（`config/boot-plan.conf`、`config/boot-plan-la.conf`、`scripts/check-default-entry.py`）**
   - Wave 1（`run.OzpIBxTR`，205 候选）：+39 例四列零失败（`+323 / +321 / +317 / +321 = +1,282`）
   - Wave 2（`run.nrJVxwsQ`，18 候选）：+5 例四列零失败（`+28 / +24 / +24 / +24 = +100`）
   - 合计新增 **+44 例**，默认 `ltp-musl`/`ltp-glibc` 由 **528 例**扩至 **572 例/组**（保留 `boot-plan-la.conf` `LD_LIBRARY_PATH=/glibc/lib`）。

## 验证证据（未提交工作树，基于 `25c54d3`）

- **本地门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（**352/352** 宿主单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、**29/29** Python 回归与 `make all` 全通过。
- **服务器串行验收（复用只读 `run.OUXVQt2c`，1 GiB 单核，<=16 宿主逻辑 CPU，带 `</dev/null`）**：
  1. `pthread-check`（`run.uGURTrC2`）：退出码 `0`
  2. `contest-check`（`run.htOcCMUi`）：退出码 `0`
  3. `aux-disk-check run.OUXVQt2c`（`run.ID58fMHg`）：退出码 `0`
     *注：前三步后仅在 `run.TF852dQe` 捕获 `mq_timedsend01` 超时返回 `-EAGAIN` 而非 `-ETIMEDOUT`，在 `process.rs` 补齐 `-110` 修正后执行最终第 4 步。*
  4. `default-entry-check run.OUXVQt2c`（`run.HMX5WZXX`，归档 `1edd85c2...`，日志 `logs/remote/run.HMX5WZXX/logs/default-entry.BXpgZQRV`，`kernel-rv` `a1172d248608249d64bbb78ac05c44c30074254e363eca82906b489c5ebe89bb`，`kernel-la` `75771898dc59a40f4eac84dee74cd35df111189883827524e77218b8e6ef98f6`）：退出码 `0`
     - **RV64**：**24/24 组 PASS**，耗时 **`2357 s`**（距 `3600 s` 余量 **`1243 s`**），`ltp-musl` **572/572 (`passed=3236`)**、`ltp-glibc` **572/572 (`passed=3233`)**，`failed=broken=warnings=0`，`frames=257250` 平衡，原盘 SHA-256 不变。
     - **LA64**：**24/24 组 PASS**，耗时 **`2015 s`**（距 `3600 s` 余量 **`1585 s`**），`ltp-musl` **572/572 (`passed=3211`)**、`ltp-glibc` **572/572 (`passed=3233`)**，`failed=broken=warnings=0`，`frames=257186` 平衡，原盘 SHA-256 不变。
     - **四列 LTP `Summary: passed` 合计**：**`12,913`**（较 `25c54d3` 的 `11,531` **+1,382**，约为初始 `3,342` 基线的 **3.86×**）。

## 已知限制与后续工作

- `inotify` 尚未覆盖 `/proc/sys/fs/inotify/*` 参数文件、`IN_ATTRIB`（`chmod`/`chown`/`utimensat`）及 `mprotect` 对 `F_SEAL_WRITE` 共享映射的拦截；双架构仍保留 `1243–1585 s` 时间余量，后续可在官网复验确认无回退后再视需要推进第四阶段。
- 本阶段全部改动留在未提交工作树，待用户审阅并授权后再拆分提交或推送。
