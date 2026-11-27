# 2026-11-27 Phase 2k IPv4 回环套接字

以 `67a6aff` 和 Phase 2j 未提交工作树为基础，补齐原盘 `socket` 用例使用的 UDP 收发和 TCP 连接。旧 `run.fSrQEbJu` 的原盘串口报出 `AF_INET`、UDP、TCP 的 socket、bind、getsockname、setsockopt、sendto、recvfrom、listen、connect、accept 均未实现。用例先绑定通配地址及端口 0，其后向 127.0.0.1 发送一字节 UDP 数据，再建立一个 TCP 连接。原始用例镜像提供独立核对。[libc-test socket.c](https://github.com/AssemblyScript/libc-test/blob/master/src/functional/socket.c)

实现从 `syscall.rs` 的 LP64 socket 调用进入正常 FD 分配和 `file.rs`，共用既有 `O_NONBLOCK`、`FD_CLOEXEC`、等待、超时、以及信号返还边界。[设计](../design/ipv4-loopback.md)

## 已执行验证

- 本地 `make check` 337 项宿主单测、双架构默认和 contest Clippy 均通过。29 项脚本回归通过。日志为 `logs/phase2k-local.log`。
- RV64 隔离目录 `logs/phase2k-socket-check.kk_b2gd0/` 用 QEMU 6.2.0、1 GiB、单核和只读原盘直跑 `/musl/entry-static.exe socket`。正常关机，ELF 退出 0，未支持系统调用为 0。目录保留临时启动计划、内核 SHA-256 和串口。
- 双架构定向入口 `tests/user/proc-stat.c` 验证实际 UDP 内容、通配绑定、临时端口、同地址占用、非阻塞空队列、拷贝失败保留报文、截断、发送者地址和接收截止点。TCP 覆盖 FD 标志、连接和接受、流读、关闭后先清空数据再 EOF。

## 冻结归档

远端容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。pre-20250615 原盘复用 `run.OUXVQt2c` 的压缩资产，guest 1 GiB、单核、只读。各次运行的实际退出、归档和结果见 `logs/remote/<run>/run.txt`、`task.log` 及其 `logs/` 子目录。

未提交源码归档 SHA-256 为 `7176ee6ffac9f5e857bf08c0780b8870d0c675f953e59920201f9a339a3481fb`。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.zPVePwMo` | `bash scripts/remote.sh pthread-check` | 状态 0，双架构回环定向门禁、337 项宿主测试及其余核心探针通过 |
| `run.hQ6yZ3cq` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，双架构各静态 107/107、动态 110/110，原盘哈希一致且回收平衡 |
| `run.4gGA3HQF` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 双架构各 8 组默认入口和资源回收通过 |

逐例对照 `run.fSrQEbJu`，两架构均只有静态和动态 `socket` 从失败转为通过，其余 215 项一致。原盘串口位于 `logs/remote/run.hQ6yZ3cq/logs/libctest-riscv64.qziwY3u5/` 与 `logs/remote/run.hQ6yZ3cq/logs/libctest-loongarch64.nXJ97ouz/`。恢复的默认内核 SHA-256 为 RV64 `80ccbb72d2b6f1f66b255296819df9a92a472d21002f2b999549c23356e16da3` 与 LA64 `805aad3bd31649e45a68a210894bd60d37bf427bdbcd3af9b06b2f916541edc2`。

结果为项目的离线原盘观测。后续网络范围包括跨进程族命名空间、外部网卡以及本阶段未实现的套接字操作。
