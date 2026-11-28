# 2026-11-27 Phase 3k `/dev/urandom`、完整回环套接字选项、捕获 `SIGALRM` 与双架构 `netperf` + `iperf3` 全量通关

## 问题与基线诊断

官方 pre-20250615 盘中除已打通的 `basic`/`busybox`/`lua`/`libc-bench`/`libctest`/`iozone`/`cyclictest`/`lmbench` 外，还包含 `netperf_testcode.sh`（5 项：`UDP_STREAM`、`TCP_STREAM`、`UDP_RR`、`TCP_RR`、`TCP_CRR`）与 `iperf_testcode.sh`（6 项：`BASIC_UDP`、`BASIC_TCP`、`PARALLEL_UDP`、`PARALLEL_TCP`、`REVERSE_UDP`、`REVERSE_TCP`），均运行于 `127.0.0.1` 回环网络。

RV64 `musl` 首轮基线摸底（`logs/net-baseline-rv.R0TD5BzI/serial.log`，`unsupported=0`）精准暴露 4 组顺序阻塞：
1. `iperf3`：`failed to open /dev/urandom: No such file or directory`；
2. `netperf`：`getaddrinfo returned -11 System error`（musl `getaddrinfo("127.0.0.1", NULL, AF_UNSPEC)` 创建 UDP 套接字并调用 `connect(203)` 测路由可达性，此前 `socket_io.rs` 对 `State::Datagram` 返回 `-95 EOPNOTSUPP`）；
3. `netperf` 越过 `getaddrinfo` 后（`logs/net-probe2-rv.1mS8v9gn`）停在 `setsockopt(SO_SNDBUF)` 返回 `-92 ENOPROTOOPT`，`iperf3 -s` 亦因缺 `SO_REUSEADDR`/`getsockopt`/`shutdown` 退出；
4. 补齐基础 `setsockopt`/`getsockopt`/`shutdown` 后（`logs/net-probe3-rv.1LoVWaEC`），`iperf3` 3 项 TCP（含 5 并发流 `PARALLEL_TCP`）全部 `success`，但 `iperf3` 3 项 UDP 因服务端在 `connect()` 已连接 UDP 套接字后以 `SO_REUSEADDR` 重新绑定 `5001` 端口报 `EADDRINUSE`，而 `netperf UDP_STREAM` 因 `SIGALRM` 未在 `CAUGHT_SIGNALS` 无法投递用户态 1 秒定时结束处理函数而超时。

## 设计与实现

- **`/dev/random` 与 `/dev/urandom`（`kernel/src/fs/vfs.rs`、`kernel/src/fs/procfs.rs`、`kernel/src/file.rs`）**：在 `DeviceKind` 新增 `Random`（`rdev = 0x108`）与 `Urandom`（`rdev = 0x109`），接入 `/dev` 目录与 `memory_device()` 分发；读取复用 `crate::entropy::Stream`（有界 `MAX_READ = 256` 暂存并读后清零），写入按字符设备丢弃；同步更新 `procfs.rs` 单测校验 6 项 `/dev` 目录与 `rdev`。
- **UDP `connect`、`SO_REUSEADDR` 共存绑定与 `MSG_PEEK`（`kernel/src/socket_io.rs`）**：将 `State::Datagram` 扩展为 `{ peer: Option<Address>, rx }`，支持 `connect(203)` 绑定目标或 `AF_UNSPEC` 解绑、已连接 UDP `write`/`send`/`getpeername`；当双方均设 `SO_REUSEADDR` 且既有 UDP 套接字已连接对端时允许新建同端口监听套接字，并在 `find_datagram(destination, from)` 中优先投递给精确匹配对端的已连接套接字，再回退到未连接监听套接字；接收路径支持 `MSG_PEEK (0x2)` 不出队。
- **套接字选项与半关闭（`kernel/src/syscall.rs`、`kernel/src/socket_io.rs`）**：在 `syscall.rs` 将分发范围扩至 `198..=210`，在 `socket_io.rs` 实现 `setsockopt(208)`（`SOL_SOCKET`：`SO_REUSEADDR`/`SO_DONTROUTE`/`SO_SNDBUF`/`SO_RCVBUF`/`SO_KEEPALIVE`/`SO_LINGER`/`SO_REUSEPORT`/`SO_RCVTIMEO`/`SO_SNDTIMEO`；`IPPROTO_TCP`：`TCP_NODELAY`/`TCP_MAXSEG`/`TCP_CORK`/keepalive；`IPPROTO_IP`：`IP_TOS`/`IP_TTL`/`IP_MTU_DISCOVER`）、`getsockopt(209)`（含 `SO_TYPE`/`SO_ERROR`/`SO_SNDBUF`/`SO_RCVBUF`/`TCP_INFO`）与 `shutdown(210)`（`SHUT_RD`/`SHUT_WR`/`SHUT_RDWR` 半关闭与对端 EOF/EPIPE 联动）。
- **捕获 `SIGALRM` 交付（`kernel/src/task/signal.rs`）**：将 `SIGALRM` 加入 `CAUGHT_SIGNALS`（沿用已有 `SI_KERNEL = 0x80`），移除 `rt_sigprocmask` 中对挂起捕获 `SIGALRM` 的 `-95` 拒绝（保留 `SIGTERM` 边界），新增宿主单测 `caught_sigalrm_is_delivered_with_si_kernel`（累计 340 项）。
- **双架构门禁脚本（`scripts/net-probe.sh`、`scripts/remote.sh`）**：新增 `scripts/net-probe.sh` 并注册 `net-baseline` 远端入口，严格校验双架构 × 双 libc 的 `netperf` 5/5、`iperf` 6/6、`GROUP START/END`、`unsupported=0`、原盘前后哈希与帧/根堆回收。

## 本地验证证据

被测源码为 `HEAD = a9d6fca` 加 Phase 3f–3k 未提交工作树（暂存区为空）。环境：Rust `nightly-2025-05-20`，本地 QEMU `9.2.1`（`QEMU_CONTEST_DEVICES=0`），单 hart、1 GiB 内存，只读 pre-20250615 原盘。

- **静态检查与回归**：`make check`（`fmt`、**340** 项宿主单测、双架构默认 Clippy）、双架构离线 `contest` Clippy（`-D warnings`，留存并修复首轮 `single_element_loop` 与 `manual_range_patterns`）、`bash -n scripts/net-probe.sh scripts/remote.sh` 与 29 项 Python 脚本回归全部通过。
- **双架构 × 双 libc 原盘 `netperf` + `iperf3` 全量门禁（44/44 全部 `success`）**：
  - 复现命令：`QEMU_CONTEST_DEVICES=0 bash scripts/net-probe.sh <arch> logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-{rv,la}.img </dev/null`
  - 证据目录：`logs/net-riscv64.wiuWPDzm`（RV64 `musl`/`glibc`）、`logs/net-loongarch64.mkWnt4ci`（LA64 `musl`/`glibc`）

| 架构与 libc | `netperf`（5 项） | `iperf3`（6 项） | `unsupported` | 原盘哈希与帧/根堆 |
| --- | --- | --- | ---: | --- |
| RV64 musl | **5/5 success**（`exited=0`） | **6/6 success**（含 `GROUP END`） | 0 | 一致 / `balanced=true` |
| RV64 glibc | **5/5 success**（`exited=0`） | **6/6 success**（含 `GROUP END`） | 0 | 一致 / `balanced=true` |
| LA64 musl | **5/5 success**（`exited=0`） | **6/6 success**（含 `GROUP END`） | 0 | 一致 / `balanced=true` |
| LA64 glibc | **5/5 success**（`exited=0`） | **6/6 success**（含 `GROUP END`） | 0 | 一致 / `balanced=true` |

已执行 `make all` 恢复默认构建产物：
- `kernel-rv` SHA-256：`64e5f7ba7ecfa87216929fc2e280fe6d78df2533d60594b4fa55fe9a1fc46bad`
- `kernel-la` SHA-256：`5b061bf8f080c64d479d2d44b076cfa184b850c581124b84e60a6bb3a9f5606c`

## 边界与后续

- `iperf_testcode.sh` 在脚本末尾未终止后台 `iperf3 -s -D` 守护进程，因此在输出 `#### OS COMP TEST GROUP END iperf-* ####` 后由组预算（45 s）有序回收全部孤儿进程与资源（帧与根堆均平衡）。
- 当前仍限于进程族内 IPv4 回环网络，不含外网网卡协议栈或 IPv6。
- 本轮未执行远端上传（沿用审批边界），未执行 `git add`、`git commit` 或 `git push`。
