# 2026-11-27 Phase 2j 动态 TLS 与私有 expedited `membarrier`

以 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 和 Phase 2i 未提交工作树为基础，定位原盘动态 `tls_get_new_dtv` 的失活并实装它所需的屏障。作用域、fork/exec 注册生命周期和双架构共享机制见 [单核 membarrier 设计](../design/membarrier.md)。

## 隔离复现与正反例

使用本地 RV64 QEMU 6.2.0、单核、1 GiB 和未修改的只读原盘，配置 `group-command tls-dtv /musl 8 /musl/entry-dynamic.exe tls_get_new_dtv`，动态解释器绑定与正式探针一致。临时构建为 `contest,syscall-audit-detail`，仅增加本地 `membarrier`、`tkill` 和 futex 跟踪。

第一次自定义 DTB 启动遇到 `FDT_ERR_EXISTS`，QEMU 6.2.0 会在加载时添加 `fw-cfg`。隔离夹具移除已转存的同名节点，并在旧 QEMU 缺少种子时使用宿主生成的 `/chosen/rng-seed`。该夹具仅用于本地复现，种子值未输出，生产内核熵路径沿用现有实现。首次失败串口与修正后的夹具均留档。

| 本地证据 | 观察 |
| --- | --- |
| `logs/phase2j-tls-trace.6f1u8ihx/serial-retry.log` | 旧诊断内核 SHA-256 `71bc1fa0612353ba47070b0103efcc4f47c9aaf2b97c90ede1051af942353186`。先后收到 `membarrier` 16 和 8。之后向十个 TID 发送信号 34 均返回 `-95`，主线程与十个工作线程停驻 futex，组超时 |
| `logs/phase2j-tls-check.monzguan/serial.log` | 修改后诊断内核 SHA-256 `fc6cb80cefe39696d1a2e27e673c16e268951ce16ebe0b5585871698a158fdf2`。同夹具、同原盘，命令 16 和 8 进入已实现路径，信号 34 回退消失，ELF 退出 0，未支持 syscall 统计为 0 |

还通过本地 Linux 的原始调用对照状态：未注册为 `EPERM`，注册后成功，子进程 fork 继承，成功 exec 后恢复未注册；非法 flags 和未知命令为 `EINVAL`。实际原盘因果来自本项目串口，Linux 对照用于验证 ABI 决策。

## 门禁与冻结归档

`tests/user/pthread_clone.c` 验证命令位、无效注册、兄弟线程共享、fork 继承与 cpu_id 在当前命令中的无关性。`tests/user/exec.c` 的 RV64 探针验证失败 exec 保留注册、成功 exec 清除。宿主单测验证命令、errno 和注册顺序。本地 `make check`、双架构 `contest` Clippy、337 项宿主单测及 29 项脚本回归通过，日志为 `logs/phase2j-local-check.log`。

远端容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，pre-20250615 原盘复用 `run.OUXVQt2c` 压缩资产，guest 为 1 GiB、单核、只读。最终未提交源码归档 SHA-256 为 `4c6e66fbd8d54fdd77453e6f0853cc9d5d73af5e9080e0982c83564b38d790dd`。运行状态、配置和证据位于 `logs/remote/<run>/run.txt`、`task.log` 和对应 `logs/` 子目录。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.gso0uNzA` | `bash scripts/remote.sh pthread-check` | 状态 0，337 项宿主单测、双架构 membarrier 定向、RV64 exec 及其余核心探针通过 |
| `run.fSrQEbJu` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | 状态 0，双架构各静态 106/107、动态 109/110，共 215/217；正常关机，原盘摘要一致，帧和堆回收平衡 |
| `run.UfRDGdrL` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组默认入口与资源回收通过 |

与 Phase 2i 的 `run.prO9cFhk` 逐例比对，两架构都只有动态 `tls_get_new_dtv` 由超时转为 `Pass!`，其余 216 项结果一致。最终原盘串口分别位于 `logs/remote/run.fSrQEbJu/logs/libctest-riscv64.E4IzVHeB/musl.serial.log` 与 `logs/remote/run.fSrQEbJu/logs/libctest-loongarch64.qscF1xl3/musl.serial.log`。双架构定向串口在 `logs/remote/run.gso0uNzA/logs/pthread-probe.npqysh6K/`，RV64 exec 串口在 `logs/remote/run.gso0uNzA/logs/exec-probe.8TAVTfvC/serial.log`。同轮 RV64 产物的 `Membarrier::dispatch` 反汇编显示注册路径和私有屏障路径均生成 `fence rw,rw`，摘要在 `logs/phase2j-rv-fence-disassembly.log`。

三轮源码归档一致，任务和证据取回均为状态 0，恢复的默认内核跨三轮逐字节相同。产物 SHA-256 如下。

- RV64 `0ec9998a792de8251fbb0a85e8597db4f09f0852755a00e29041f38066dcb928`
- LA64 `a41417c8f377d0f00c8cd9733c44df737009c463b84f037db955d7ded77e10ea`

各架构剩余静态、动态 `socket` 两项。下一轮先跟踪原盘的套接字调用、地址和报文流向，再确定需要的最小网络机制。本轮结论来自离线只读原盘观测，官网分数未重测。
