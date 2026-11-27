# 2026-11-26 Phase 2h `/dev/null` 与 `/dev/zero`

在 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 和 Phase 2g 未提交增量上，解除原盘 `stat` 和 `syscall_sign_extend` 的设备缺口。实现入口、双架构 ABI、权限、共享 FD 位置与下层目录保护见 [字符设备设计](../design/memory-devices.md)。

## 定向验收

- `fs/procfs.rs` 的宿主测试验证无 RTC 和无下层 `/dev` 时仍发布两个字符节点，存在下层目录时保留其身份和其他条目，设备名只出现一次。若下层 `/dev` 是文件，`/dev/zero` 仍为 `ENOTDIR`。
- `tests/user/proc-stat.c` 在真实 FD 路径验证 `stat`/`fstat`/`statx` 的 1:3、1:5、字符类型及大小，覆盖写打开时的 `O_TRUNC`、读写访问模式、向量及定位 I/O、null EOF、zero 页边界部分成功、首字节 `EFAULT`、丢弃受保护页负载、位置重置、禁止删除节点和 `ftruncate` 拒绝。两架构均打印 `NULL ZERO CHAR STAT AND DEVICE IO OK`。
- 初次本地构建因设备迭代器闭包捕获 `ReadOnlyProc` 的下层引用触发 `E0700`。改为只复制设备可用态和 RTC 开关后，本地 `make check`、双架构 `contest` Clippy 和 335 项宿主测试通过。日志分别在 `logs/phase2h-local-check.log`、`logs/phase2h-final-local-check.log`。29 项脚本回归通过。
- 用最终 `run.OseNaYSu` 的 RV64 proc-stat 只读探针盘运行上一轮 `run.EYLyYquS/kernel-rv`，本地 QEMU 6.2.0 正常关机，ELF 在打开节点时失败并退出 99，见 `logs/phase2h-predevice-negative.log`。同夹具用新内核运行通过。夹具 SHA-256 为 `2df6de096f35c6f37b1167e2ed9fb3d3944543ebb517dbcaecfd000b1df6e34d`。
- `logs/phase2h-device-check.9h0r8kbr/source` 中的隔离配置，用本地 RV64 QEMU 6.2.0、1 GiB 单核、同一只读原盘直接运行静态 `stat` 与 `syscall_sign_extend`。两例均退出 0。诊断内核 SHA-256 为 `0576b5e64196e07306e7c3210cd9629a3cf914421e327c912aaa4df990b5d0d5`，该目录留存 `source/config/boot-plan.conf`、输入摘要和串口。

## 冻结归档与原盘

远端容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，原盘 pre-20250615 复用 `run.OUXVQt2c` 的压缩资产，guest 1 GiB、单核、只读。源码快照未提交，归档 SHA-256 为 `83e2009e021e93e2617deae4c1939fb940119d00dd3a76b399eb6730d52393ec`。各轮证据位于 `logs/remote/<run>/run.txt`、`task.log` 与其 `logs/` 目录。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.OseNaYSu` | `bash scripts/remote.sh pthread-check` | 状态 0，335 项宿主单测、双架构 Clippy、proc-stat 新设备探针及其余核心探针通过 |
| `run.PB03aI70` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，双架构各静态 103/107、动态 106/110，共 209/217；正常关机，原盘哈希一致，帧和堆回收平衡 |
| `run.aqqqIPc8` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组默认入口通过，hwclock、df 和资源回收均通过检查 |

与 Phase 2g 的 `run.yUiN5qrn` 逐项对照，两架构各新增四项通过，分别为 `stat` 和 `syscall_sign_extend` 的静态、动态入口。其余 213 项结果一致，runner 等待错误均为 0。RV64 与 LA64 串口分别为 `logs/remote/run.PB03aI70/logs/libctest-riscv64.Af3qeAJL/musl.serial.log` 与 `logs/remote/run.PB03aI70/logs/libctest-loongarch64.TWcteXD2/musl.serial.log`。

三轮源码归档一致，任务及证据取回均为状态 0，默认内核跨三轮逐字节相同。产物 SHA-256 如下。

- RV64 `713c14724543b5d94edb3691100591671318a51ad83ba374e4e265b2dedbef1a`
- LA64 `0020bc32e6f63700b3eee16ef33cba01972e3c5e09b053a97ef9576c0885e665`

每架构剩余四项静态失败为 `pthread_cancel_points`、`pthread_cancel`、`pthread_cancel_sem_wait` 和 `socket`。动态剩余 `pthread_cancel_points`、`pthread_cancel`、`socket` 和 `tls_get_new_dtv`。下一轮优先给原盘线程取消用例加定向跟踪，核对线程定向信号、处理程序和阻塞取消点的交接。TLS 超时的因果关系仍须单独验证。本轮结论来自只读原盘离线运行，官网分数未重测。
