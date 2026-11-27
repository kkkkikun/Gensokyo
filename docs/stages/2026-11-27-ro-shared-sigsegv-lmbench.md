# 2026-11-27 Phase 3e 只读下层文件 `MAP_SHARED`、捕获 `SIGSEGV` 页故障恢复与 `lmbench` 推进

以本地里程碑提交 `ed1c7eb`（及工作树 Phase 3b–3d 增量）为基础，针对 Phase 3d `run.n1HIHzpb` 暴露的 `lmbench` 第 10 项 `lat_sig prot` 阻塞（`mmap: Not supported` 与用户态保护页故障恢复），补齐只读下层文件 `MAP_SHARED` 映射与捕获 `SIGSEGV` 页故障交付，将双架构 × 双 libc 四组 `lmbench` 通过项从 9 项推进至 14 项。

## 问题定位与实现

1. **只读下层文件 `MAP_SHARED` 映射**：`lat_sig prot` 以 `MAP_SHARED` 只读映射下层只读盘上的二进制文件，随后调用 `mprotect(PROT_NONE)` 触发保护故障并由捕获的 `SIGSEGV` 处理器解除保护。此前 [file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 拒绝所有下层磁盘文件（`Node::Disk`/`Node::Fat`）的 `MAP_SHARED`。因下层镜像只读不可写，现允许 `!permissions.write` 的只读 `MAP_SHARED` 复用只读 `FilePrivate` 映射；可写 `MAP_SHARED` 仍返回 `-EACCES`。
2. **双架构用户页故障上送与 `SIGSEGV` `si_addr` 编码**：
   - 在 [signal.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/signal.rs) 为 `SignalInfo` 新增 `addr: Option<usize>` 与 `SignalInfo::fault(SIGSEGV, fault_address)`，按 Linux LP64 `siginfo_t` 布局将故障地址写入 `si_addr`（偏移 `16..24`）并填写 `si_code = 2`（`SEGV_ACCERR`）。
   - 在 [arch/riscv64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/trap.rs)（`code` `12`/`13`/`15`）与 [arch/loongarch64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs)（`code` `1..=7`）将全部用户态页故障统一以 `UserEvent::PageFault` 上送 `Family`。
   - 在 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 新增 `Thread::deliver_fault_signal`：收到 `UserEvent::PageFault` 时先仅对栈增长候选地址尝试按需扩栈；若非栈增长且非 `file_eof_fault`，在 `SIGSEGV` 未被屏蔽且进程已安装捕获处理器时构建用户信号帧交付 `SIGSEGV`，经 `rt_sigreturn` 恢复原上下文并重执行故障指令；否则维持原有 `UserEnd::Faulted` 终止语义。
3. **双架构探针与原盘预算**：在 [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh) 新增 `test_ro_shared_mmap_and_caught_sigsegv`（`RO SHARED MMAP AND CAUGHT SIGSEGV RECOVERY OK`，校验只读下层文件 `MAP_SHARED`、`mprotect(PROT_NONE)` 触发故障、`si_addr` 匹配、`mprotect(PROT_READ)` 后 `rt_sigreturn` 恢复读取）；将 [lmbench-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/lmbench-probe.sh) 单组预算提升至 `240 s`（外层超时 `300 s`）。

## 验证证据

- **本地检查**（`logs/phase3e-local.log`）：`cargo fmt --all --check`、`338 passed; 0 failed` 宿主单测、RV64/LA64 默认及 `contest` 四组 Clippy `-D warnings` 与 29 项 Python 脚本回归全部通过。
- **远端同冻结归档三连串行验证**（源码归档 `f76b85b036d1356af627af96e50cf965a9d8a349862e7d066fb971d067999890`，基于 `ed1c7eb`）：

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.dVCOE5Po` | `bash scripts/remote.sh pthread-check` | `Status: 0`，338 项宿主单测、四组 Clippy、双架构 `RO SHARED MMAP AND CAUGHT SIGSEGV RECOVERY OK` 及全部核心探针通过 |
| `run.RQCJQeRo` | `bash scripts/remote.sh lmbench-baseline run.OUXVQt2c` | `Status: 0`，原盘只读哈希一致、帧与根堆均 `balanced=true`；RV64/LA64 × `musl`/`glibc` 四组均通过 **14** 项 `lmbench` 基准（较 Phase 3d 新增 5 项），随后遇到 `write: wanted=8192 got=4096`、`unsupported=[71]`（`sendfile`）并于 `240 s` 超时 |
| `run.iZXx3VtU` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0`，双架构各 8 组默认入口与资源回收全部通过 |

三轮恢复的默认内核逐字节一致：
- `kernel-rv`：`c4cdb8372b7ca2faebe2ea7829ff918b089984d4c493f9298823ef9a3443440b`
- `kernel-la`：`202e2ef4aa0f9f61d584705648e7a218edc8adc21b2f0802619bbc97777505e7`

`run.RQCJQeRo` 新增通过的 5 项 `lmbench` 实测数据（连同前 9 项合计 14 项）：

| 基准项 | RV64 `musl` | RV64 `glibc` | LA64 `musl` | LA64 `glibc` |
| --- | --- | --- | --- | --- |
| `Protection fault` | `72.4545 us` | `72.8182 us` | `118.7812 us` | `125.3500 us` |
| `Pipe latency` | `414.4227 us` | `412.6167 us` | `631.0390 us` | `621.3991 us` |
| `Process fork+exit` | `3715.5000 us` | `4644.0000 us` | `5991.0000 us` | `9062.0000 us` |
| `Process fork+execve` | `4695.6667 us` | `5704.0000 us` | `7152.0000 us` | `10274.0000 us` |
| `Process fork+/bin/sh -c` | `79254.0000 us` | `99006.0000 us` | `105409.0000 us` | `289259.0000 us` |

## 已知限制与后续工作

- `run.RQCJQeRo` 暴露的下一组 `lmbench` 阻塞明确集中在三点：(1) 普通文件单次 `write` 被截断为 `4096 B`（`write: wanted=8192 got=4096`），导致 `lmdd` 报 `File /var/tmp/XXX write bandwidth:0 KB/sec` 及后续 `lat_pagefault: /var/tmp/XXX too small`；(2) `unsupported sequence=[71]`（`SYS_SENDFILE`）；(3) 后续子测在 `240 s` 预算内超时。
- 只读下层文件 `MAP_SHARED` 仅对不可写下层卷开放，未支持对下层文件进行可写 `MAP_SHARED`（仍返回 `-EACCES`）。
- Phase 3b–3e 均为基于 `ed1c7eb` 的未提交增量，待用户审阅授权提交。
