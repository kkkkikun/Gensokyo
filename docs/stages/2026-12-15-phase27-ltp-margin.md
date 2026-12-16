# Phase 27：LTP 满分余量扩容（`ltp-musl` `10,153` / `ltp-glibc` `10,334`）

- 日期：2026-12-15
- 基准提交：`d8b430b`（Phase 19–26 已推送至 `origin/main`；本阶段全部改动留在未提交工作树，待用户审阅授权）
- 资产与工具链：固定只读官方双盘 `run.FXpNzNAV`（`pre-20250615`，RV64 `95973543db6b`、LA64 `1aa79d03cf41`），容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust `nightly-2025-05-20`，guest `1 GiB` / `-smp 1`。

## 问题与目标

此前官网实测中，`ltp-glibc` 原始分为 `10,144`（超 `10,000` 封顶线 `+144`），而 `ltp-musl` 在远端自测为 `10,011`（仅 `+11` 余量），在官网评测机抖动下曾跌至 **`9,987`**（距 `10,000` 满帽差 13 分）。本阶段目标是在**零性能热路径侵入**的前提下，通过只读官方盘普查与冷路径 Linux/POSIX ABI 补齐，为 `ltp-musl`（及 `ltp-glibc`）建立充足的 `10,000` 封顶余量，同时保证全部 24 组双架构回归零失败、堆帧完全平衡。

## 关键实现与设计取舍

全部内核改动均位于冷路径系统调用与初始化绑定，未触碰 `trap.S`、`phys.rs`、`pipe.rs`、`user.rs`、`user_vm.rs` 及任何 `dispatch_fast`/`read_fast`/`write_fast`/`open_fast`/`close_fast` 热路径：

1. **LTP 组 `/bin/cp` 绑定**（[boot-plan.conf](../../config/boot-plan.conf)、[boot-plan-la.conf](../../config/boot-plan-la.conf)）：
   - 筛查定位 LTP `tst_test.c:949` 拷贝 `*_child` 辅助二进制时调用 `/bin/cp`；为 `ltp-musl` 与 `ltp-glibc` 补充 `bind-group-file ... /bin/cp /{musl,glibc}/busybox`（总绑定数 `3 + 5 = 8`，恰好满足既有 `MAX_BINDINGS = 8` 约束，无需扩容），直接解锁 `execve05`/`pipe2_02` 及后续 `execve*`/`execveat*` 用例。
2. **冷路径 Linux/POSIX ABI 补齐**（[process.rs](../../kernel/src/process.rs)、[file.rs](../../kernel/src/file.rs)、[exec.rs](../../kernel/src/exec.rs)、[fd.rs](../../kernel/src/fd.rs)、[syscall.rs](../../kernel/src/syscall.rs)、[event_io.rs](../../kernel/src/event_io.rs)、[keyring.rs](../../kernel/src/keyring.rs)、[socket_io.rs](../../kernel/src/socket_io.rs)、[procfs.rs](../../kernel/src/fs/procfs.rs)）：
   - **`SYS_EXECVEAT (281)` 与 `execve` 权限/写占用校验**：新增 `Input::capture_at`（支持 `AT_EMPTY_PATH` 空路径）、`Files::fd_exec_path`、`Files::has_open_writer` 与 `fd::Table::slot_count`；`execve`/`execveat` 补齐非 root `X_OK` DAC 校验（`-EACCES`）、活动写打开文件检测（`-ETXTBSY`）与 `AT_SYMLINK_NOFOLLOW`（`-ELOOP`），解锁 `execve02`、`execve04`、`execveat01`、`execveat02`。
   - **能力集与 `prctl` / `socket` / `open_by_handle_at`**：`FsCred` 增补 `cap_dac_read_search` 与 `cap_net_bind_service`（复用既有填充位，零堆增长）；`SYS_PRCTL` 补齐 `PR_CAPBSET_DROP (24)` 与 `PR_SET_SECUREBITS (28)` 的 `CAP_SETPCAP` 校验（`prctl02`）；`SYS_BIND` 对 `AF_INET` 特权端口 `1..1024` 校验 `cap_net_bind_service`（`bind02`）；`SYS_OPEN_BY_HANDLE_AT` 补齐 `cap_dac_read_search`、零字节句柄 `-EINVAL`、陈旧/非节点 `mount_fd` `-ESTALE` 与符号链接 `-ELOOP`（`open_by_handle_at02`）。
   - **VFS / `xattr` / `epoll` / `keyring` / 调度 / `/proc`**：
     - `xattr_dispatch` 合并 `apply_mknod_special` 后对非普通文件/非目录节点的 `user.*` 属性严格遵循 Linux `fs/xattr.c:xattr_permission()`——`getxattr` 返回 `-ENODATA (-61)`，`setxattr`/`removexattr` 返回 `-EPERM (-1)`（同时通过 `setxattr02` 与 `getxattr02`）。
     - `unlinkat`/`renameat2` 补齐粘滞位 `S_ISVTX (0o1000)` 归属校验 `check_sticky_dir`（`rmdir03`、`rename09`、`rename12`）。
     - `epoll_ctl(EPOLL_CTL_ADD)` 补齐嵌套环路检测（`-ELOOP`）与 4 层深度上限（`EP_MAX_NESTS = 4`，`-EINVAL`）（`epoll_ctl04`、`epoll_ctl05`）。
     - `KeyringStore::join_session` 拒绝 `.` 开头的内核保留密钥环名称（如 `.builtin_trusted_keys`，返回 `-EPERM`）（`keyctl08`）。
     - `SYS_SCHED_RR_GET_INTERVAL` 对 `SCHED_FIFO (1)` 线程返回 `{0, 0}`（`sched_rr_get_interval02`）。
     - `pidfd_pid` 显式接收调用者 `caller_pid`，保证 `/proc/self` 目录 fd 在 `UserEvent::Process` 边界正常解析；`ReadOnlyProc::mount_id` 为 `/proc` 与 `/dev` 返回独立挂载标识。
3. **默认启动计划与验收脚本扩容**：
   - 将四列 100% 清洁通过的 **23 项**新版 `Summary:` 用例（`bind02`、`bind03`、`clone301`、`epoll_ctl04`、`epoll_ctl05`、`execve02`、`execve04`、`execve05`、`execveat01`、`execveat02`、`fchdir03`、`keyctl08`、`madvise01`、`mincore03`、`open_by_handle_at02`、`pipe2_02`、`prctl02`、`rename09`、`rename12`、`rmdir03`、`sched_rr_get_interval02`、`setrlimit04`、`setxattr02`）纳入双架构 `ltp-musl`（`762 -> 785` 例）与 `ltp-glibc`，另将 2 项 glibc 独享清洁通过用例（`pathconf02`、`recvmmsg01`）纳入 `ltp-glibc`（`776 -> 801` 例），并同步更新 [check-default-entry.py](../../scripts/check-default-entry.py) 逐例断言。
   - 新增 2 项宿主单测（`exec::tests::capture_at_allows_empty_path_only_when_requested`、`keyring::tests::join_session_rejects_reserved_leading_dot_names`），宿主单测累计 **363 项**。

## 筛查、排错与验证证据

| 运行标识 | 命令 / 范围 | 关键结果 |
| --- | --- | --- |
| `run.JvOAYkln` | 201 项未选 LTP 候选双架构 5 s 普查（基于 `d8b430b`） | RV64 `139 s` / LA64 `128 s`，锁定 6 项零改动 4 列全绿、2 项 glibc 独享全绿及冷路径高收益簇；实证 LA64 musl `readlink03`/`readlinkat02` 源于 musl 1.2.x 用户态 `bufsize == 0` 包装行为 |
| `run.kazuNosm` | Wave 2 31 项定向 15 s 复筛（含 `/bin/cp` 与第一批冷路径修复） | RV64 `99 s` / LA64 `99 s`，17 项 4 列全绿（`+106`）+ 2 项 glibc 独享（`+32`），定位 `open_by_handle_at02`/`epoll_ctl04`/`execve02`/`execve04`/`execveat01`/`execveat02` 缺口 |
| `run.Qtv2dhhZ` | Wave 3 7 项定向 15 s 复筛（含 `SYS_EXECVEAT` 与 4 层嵌套边界） | RV64 `2 s` / LA64 `2 s`，6/7 项 4 列全绿（`+36`，仅 `execveat03` 因缺 `mkfs.ext2` `TCONF` 剔除） |
| `run.ror8eMvV` | `bash scripts/remote.sh pthread-check` | 退出 `0`，363/363 单测、双架构探针及 `abi-probe` 堆峰值门禁全绿 |
| `run.6J4HHWvd` | 首轮 `default-entry-check run.FXpNzNAV`（暴露回归） | RV64 `1739 s` / LA64 `1633 s`，24 组完跑且堆帧平衡，仅 `getxattr02` 因 `user.*` 在特殊文件上误返 `-EPERM` 而非 `-ENODATA` 失败；已按 `fs/xattr.c` 修正 |
| 本地最终门禁 | `fmt --check`、`make check`、RV64/LA64 `default`/`contest`/`contest,perf-profile` Clippy `-D warnings`、`tests/regression`、启动计划一致性校验 | **363/363** Rust 单测、**36/36** Python 回归、6 组 Clippy 零告警、`ltp-musl=785` / `ltp-glibc=801` 完全一致 |
| **`run.z9XsjKUo`** | **最终树 `bash scripts/remote.sh default-entry-check run.FXpNzNAV`**（`logs/default-entry.tZ9Zn8xS`，源码归档 `18e3a354143e76cc2aebc8f88722df0984cba62605de633610306d26c723136f`，`kernel-rv` `70672a8629b0...`、`kernel-la` `26c11f3c675e...`） | **RV64 `1735 s`：`DEFAULT ENTRY PASS (riscv64)` 24/24**，`ltp-musl = 5,064/0`（+71）、`ltp-glibc = 5,142/0`（+87）、`libctest-musl = 217/217`、`libctest-glibc = 177/217`，只读盘 `95973543db6b` 不变；**LA64 `1649 s`：`DEFAULT ENTRY PASS (loongarch64)` 24/24**，`ltp-musl = 5,089/0`（+71）、`ltp-glibc = 5,192/0`（+87）、`libctest-musl = 217/217`、`libctest-glibc = 179/217`，只读盘 `1aa79d03cf41` 不变；双架构堆/帧均 `balanced=true` |

### LTP 余量对比（离线双架构自测，最终得分仍以官网实测为准）

| 分组 | 改动前（`run.Bxke2qmf`） | 改动后（`run.z9XsjKUo`） | 净增 | 距 `10,000` 封顶余量 |
| --- | ---: | ---: | ---: | ---: |
| `ltp-musl`（RV + LA） | `4,993 + 5,018 = 10,011` | **`5,064 + 5,089 = 10,153`** | **`+142`** | **`+153`**（原 `+11`） |
| `ltp-glibc`（RV + LA） | `5,055 + 5,105 = 10,160` | **`5,142 + 5,192 = 10,334`** | **`+174`** | **`+334`**（原 `+160`） |
| 四列总计 | `20,171 / 0 / 0` | **`20,487 / 0 / 0`** | **`+316`** | 双组均大幅高于封顶线 |

- 总耗时增幅仅 **+12 s（RV64 `1723 -> 1735 s`）** / **+21 s（LA64 `1628 -> 1649 s`）**，距 60 分钟时限仍保留约 31–32 分钟安全余量。

## 已知限制与后续工作

- 以上结果均为远端 1 GiB 单核 QEMU 实测，尚未推送并在官网评测平台复验；未执行额外性能 ABBA（因本阶段零热路径改动）。
- 待用户审阅本阶段未提交改动并确认提交与推送后，可结合官网最新成绩校准下一轮性能冲刺重点。
