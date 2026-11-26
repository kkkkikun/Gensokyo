# 2026-11-26 getrusage 资源用量查询

## 问题与设计

原 LA `getrusage` 小批选择 `getrusage01/02/04` 和对照 `wait401/402`，两套 libc 共 10 个 ELF，每项 15 s。基线 `run.91wiBTW3` 的六个 getrusage ELF 都遇到 165 返回 ENOSYS，对照均通过。`getrusage03` 涉及百 MiB 级映射和辅助程序 exec，留给独立阶段。`wait403` 继续保留先前的阻塞。

RV64/LA64 共用 165 号请求，沿用由进程族在内核根处理的路径。复用 `wait4` 的 144 字节 LP64 编码，两个 CPU timeval 以归一化微秒输出。峰值以 KiB 表达。当前单线程进程的 `RUSAGE_SELF` 与 `RUSAGE_THREAD` 都读取自身 CPU 及该进程历史和当前 mm 的最大峰值。`RUSAGE_CHILDREN` 只查询已经由 wait 转移的子树，CPU 累加、RSS 取最大值。已经退出但尚未回收的子进程仍无资格计入。

读取活动 CPU 区间的快照不会把它写回账本。结束该 syscall 后原有 finish 只累计一次。`getrusage` 不转移或消费子用量，wait4 保留原回收、状态和资源写回次序。选择器按低 32 位有符号读取，内部 wait4 的 `RUSAGE_BOTH` 不作为合法 getrusage 选择器。非法选择器返回 `EINVAL`，合法选择器的坏输出地址返回 `EFAULT`。复用完整区间验证，未新增 unsafe、分配、地址空间持有或分架构异常路径。

当前实测字段为 CPU 时间与驻留峰值，其他计数器保持零值。CPU 精度沿用现有单 hart 区间采样，线程组与完整 Linux 计量仍是独立能力。

## 验证记录

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，nightly-2025-05-20、QEMU 10.0.2、8 CPU / 16 GiB、guest 1 GiB / SMP 1。基线与最终两轮任务及取回均退出 0，逐项 ELF 结论见下表。

定向首轮 `run.cGBE6naR` 中，两架构 wait4/getrusage 已通过，旧 times 探针在睡眠记账断言处失败。arch standalone 的轮询路径与 Family 进程路径不同。后者保存请求进入 `ClockSleeping`，睡眠期间不再选择该任务执行。修正探针以单调钟验证 180 ms 实际经过，并要求 U/S 各增长至多 4 个 USER_HZ ticks，同时保留其他时间、wait 和 exec 检查。内核记账未因该失败再改动。失败串口见 `logs/remote/run.cGBE6naR/logs/times-probe.Tsi1SBn2/serial.log`，归档 `28fab8bc140a710bae02fcec334cf940bb62187f9a10b8c093af4e1b7ae6709b`。

- `bash scripts/remote.sh wait-rusage-check`（`run.wcQJQGN1`）通过 fmt、307 项宿主测试、四组 Clippy、两架构 wait4/getrusage 探针、RV64 times/exec 及双构建。裸探针覆盖三种选择器、负例、单线程时间单调、munmap 后峰值保留、活子进程隔离、wait4 用量对账和重复查询。两架构退出 0，四个子进程回收完整，未知调用为 0，帧和命名空间堆平衡。串口见 `logs/remote/run.wcQJQGN1/logs/wait-rusage.qiT3JHSu/{riscv64,loongarch64}/serial.log`。
- `bash scripts/remote.sh ltp-la-getrusage run.RDUEbjw6` 基线 `run.91wiBTW3`（归档 `8aaa7668117a5262c3f54eab47b96372f6c6a8f7f91107bfd4f9a5fbb407e5f7`），最终 `run.UvpUV7MC`（10/10 退出 0，2 TCONF、20 TPASS）。基线和最终 10 个原 ELF 指纹逐项相同，release ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，原压缩盘 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。各轮子集盘执行前后哈希一致，资源平衡。日志、输入哈希和逐项摘要见 `logs/remote/run.91wiBTW3/logs/ltp-probe.smwFArlV/`、`logs/remote/run.UvpUV7MC/logs/ltp-probe.p6IhtYdB/`。
- 定向与最终原盘使用基于 `572f673fac35421ba259ad7d90bd52814f874935` 的同一未提交源码归档 `2eabf8b4c80d136cdcdf44b4198966c07b4771d592b71e253c03de6ea6966f1e`。两架构比赛内核逐字节一致，RV64 SHA256 `f36e1c4704854d852f1c1f9b040b8231eab99e7ad2dee376d1395c9b542e40c4`，LA64 SHA256 `b06de50d59b5a78dc159a587dbc004e1caa1ecb5bc52beffa6703ecfdf6a79da`。本地通过定向宿主测试和 29 项脚本用例。扩展探针后，本地首轮裸链接因聚合初始化生成了 `memset`。改为只显式写入有效哨兵字段后，通过发布参数的 RV64 裸链接。

| 原 ELF | 基线 | 最终 |
|---|---|---|
| `musl/getrusage01` | `Exited(1)`，2 TFAIL | `exited=0`，2 TPASS |
| `musl/getrusage02` | `Exited(33)`，2 TCONF、1 TFAIL | `exited=0`，1 TCONF、3 TPASS |
| `musl/getrusage04` | `Exited(2)`，2 TBROK | `exited=0`，1 TPASS |
| `musl/wait401` | `exited=0`，3 TPASS | `exited=0`，3 TPASS |
| `musl/wait402` | `exited=0`，1 TPASS | `exited=0`，1 TPASS |
| `glibc/getrusage01` | `Exited(1)`，2 TFAIL | `exited=0`，2 TPASS |
| `glibc/getrusage02` | `Exited(33)`，2 TCONF、1 TFAIL | `exited=0`，1 TCONF、3 TPASS |
| `glibc/getrusage04` | `Exited(2)`，2 TBROK | `exited=0`，1 TPASS |
| `glibc/wait401` | `exited=0`，3 TPASS | `exited=0`，3 TPASS |
| `glibc/wait402` | `exited=0`，1 TPASS | `exited=0`，1 TPASS |

`glibc/getrusage04` 的未支持调用摘要为 `[['3', '435', '435']]`。 getrusage02 的 libc 坏指针变体由原测例设计跳过，直接 syscall 变体验证 `EFAULT`。本轮证据限于定向回归和上述原盘小批。全量 LTP、整盘 basic 和比赛平台未执行。

## 提交草案

```text
feat(task): report live and reaped usage through getrusage

Reuse the wait4 LP64 encoder and keep current CPU and RSS separate from
reaped descendants. Snapshot the active interval without changing the
accounting ledger. Check selector and user output errors.

Verified wait-rusage-check (run.wcQJQGN1) and original LA getrusage
(run.UvpUV7MC, 10/10 exit 0). Other Linux rusage fields and full LTP
remain outside this stage.

Codex analyzed the original ELF evidence, implemented the syscall and
probes, and verified and documented the stage.
```
