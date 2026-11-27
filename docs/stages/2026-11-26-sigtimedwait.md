# 2026-11-26 Phase 2e `rt_sigtimedwait` 与 `SIGCHLD`

基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 加原工作树未提交增量。目标是解除 Phase 2d 原盘 `libctest` 的 runner 等待缺口，并用实际子进程退出、超时以及 `wait4` 回收验证共用 ABI。[Phase 2d 记录](2026-11-26-phase2d-libctest.md)

[同步信号等待设计](../design/sigtimedwait.md)记录信号队列、时限、从通知到回收的所有权和双架构边界。`kernel/src/task/signal.rs` 的定向宿主测试覆盖线程未决优先、子退出合并、fork 隔离与 siginfo 字节布局。`tests/user/pthread_clone.c` 在 RV64/LA64 复用现有 pthread 原始 ABI 探针，覆盖参数错误、零超时、约 20 ms 有限等待、先退出的子进程、自身无限期停驻后发生的子退出、siginfo 写回失败仍消费通知，以及消费通知或写回故障后 `wait4` 仍可回收的边界。

## 验证

远端使用 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。原盘来自 pre-20250615，配置为 1 GiB、单核、只读，复用 `run.OUXVQt2c` 压缩资产。原始命令、退出状态及证据入口为 `logs/remote/<run>/run.txt`、`task.log` 和各轮 `logs/` 子目录。最终代码归档 SHA-256 为 `34d9c688bcfafa8f880dd7bfd006cde8ba235653376638dcd7ae852172212ed1`。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.MqVt5ieo` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组官方盘默认入口通过原有回归与回收门禁 |
| `run.y31YNjt1` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，两架构均采集到完整可判定结果，正常关机，盘哈希前后一致，根帧和根堆平衡 |
| `run.yNTvgkXL` | `bash scripts/remote.sh pthread-check` | 状态 0，双架构定向探针均打印 `SIGTIMEDWAIT ABI AND CHILD REAP OK`，330 项宿主单测以及 thread、proc-stat、wait-rusage、exec、ABI、msync 门禁通过 |

三轮任务与证据取回均为状态 0，源码归档一致。恢复后的默认内核跨三轮逐字节相同。

- RV64 `d4fb5b5bee6c88b0913dbc321da498542f04a7f6301ecb039753b5e9160f3cc9`
- LA64 `bf881d5393fb7129ee798327b258a50af529e92910274716d4d5ad9eff9805a2`

最终探针串口位于 `logs/remote/run.yNTvgkXL/logs/pthread-probe.BUUoVn28/` 下两架构的 `serial.log`。

本地最终 `make check` 通过 330 项宿主单测与双架构默认 Clippy。额外对双架构 `contest` 执行 Clippy `-D warnings`，执行脚本语法检查与 `python3 -B -m unittest discover -s tests/regression`，29 项通过。RV64 本地正例的 QEMU 为 6.2.0，串口位于 `logs/pthread-probe.jfnkemzu/riscv64/serial.log`。

## 调度反例

先导 `run.4EkhfRSM` 的较早源码归档 `e8e056028f57d11facf26dc29167e739c85e120396cffc4be93f178824543b53` 通过当时的双架构 `pthread-check`。复审发现子进程被 SIGTERM 终止时，父线程可能已经被本轮信号扫描略过。当第三线程发送 SIGTERM 后在用户态自旋，父线程仍停驻，唯一可运行线程也不会触发多就绪线程时间片。让退出通知当场完成已经停驻的 SIGCHLD 等待，可在选择下一个用户线程前发布父线程为就绪。

使用与本地正例相同的 RV64 只读探针盘 `logs/pthread-probe.jfnkemzu/riscv64/disk.img` 和 QEMU 配置，仅将 `-kernel` 改为 `logs/remote/run.4EkhfRSM/kernel-rv`，旧内核进入组超时，记录于 `logs/phase2e-prewake-negative.log`。最终内核输出 `SIGTIMEDWAIT ABI AND CHILD REAP OK`、`PTHREAD CLONE ABI AND CLEANUP OK`，同一夹具内检查了 `CLD_KILLED`、SIGTERM 的 wait 状态与后续回收。

## 原盘 `libctest` 基线

每个架构执行相同的 107 个静态与 110 个动态用例，均有成对的 START/END。两架构的逐项结果一致，runner 的 `sigtimedwait failed`、内核 PANIC/TRAP 均为 0。探针成功代表观测完整。两个原盘脚本退出状态仍为 1，以下失败留在基线。

| 架构 | 静态通过/失败 | 动态通过/失败 | 合计通过 |
| --- | ---: | ---: | ---: |
| RV64 | 99/8 | 102/8 | 201/217 |
| LA64 | 99/8 | 102/8 | 201/217 |

静态与动态共有七个失败名 `pthread_cancel_points`、`pthread_cancel`、`pthread_cond`、`socket`、`stat`、`pthread_cond_smasher`、`syscall_sign_extend`。静态额外失败 `pthread_cancel_sem_wait`，动态额外失败 `tls_get_new_dtv`。两架构的静态 syscall 审计计数均为 14，全部属于 socket 范围。动态均为 28，可见审计序列包括 `membarrier(283)` 和 socket 调用。动态 TLS 用例超时，尚缺定向证据确定其根因。

`stat` 用例直接比较 ext4 的 Unix 文件时间戳与内核从启动计数的实时时钟，`syscall_sign_extend` 首条失败是 `/dev/zero` 不存在。下一轮先把已接入的 RTC 用作实时时钟锚点，验证 `clock_gettime(CLOCK_REALTIME)`、`gettimeofday` 和文件时间戳比较，并单独验证条件变量的 futex 截止点来源。两项条件变量超时与实时时钟缺口的因果关系尚待探针。原盘总覆盖仍限于这次 musl 静态/动态观测，未获得官网分数。
