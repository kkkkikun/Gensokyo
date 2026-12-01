# 2026-11-29 服务器双架构默认入口基线

## 目标、源码与配置

以官网使用的单核、1 GiB 来确认当前默认入口各 24 组能否完整运行，保留串口、耗时、二进制、磁盘哈希和关机前的资源审计。RV64 与 LA64 串行运行。宿主容器限制为 8 CPU、16 GiB，QEMU guest 均为 `-m 1G -smp 1`；RV64 使用 VirtIO MMIO、LA64 使用 VirtIO PCI。原盘各作为单块只读设备接入，QEMU 运行前后都计算展开盘的 SHA-256。

首次命令 `bash scripts/remote.sh default-entry-check run.OUXVQt2c`，工作区基于 `95112513fa8dea94e5847bcdfda70b708ff6cf5d`，冻结归档 SHA-256 为 `f871664e5f80c4687b14eefc1f01910e47e2e84e5280297793d203de14153584`。归档包含前一轮未提交的文档，构建入口、启动计划、内核和运行脚本与该 commit 一致。默认 `make all` 构建 `release + contest`。镜像为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2、Rust nightly-2025-05-20（`rustc 1.89.0-nightly 60dabef95`）。

| 产物或原盘 | SHA-256 |
| --- | --- |
| `kernel-rv` | `41f3504378d70bd0376ed61b474be608f64715de247ec67429564e8a44dfb8ce` |
| `kernel-la` | `7ad6c45dfa92c11e927a457d1a8ef91e58a1941c7693205b6e2597f051a69463` |
| RV64 预发布压缩原盘 | `2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087` |
| LA64 预发布压缩原盘 | `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b` |
| RV64 展开盘（运行前后相同） | `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8` |
| LA64 展开盘（运行前后相同） | `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50` |

## 首轮 `run.LHpUHP9S`

| 架构 | 完整组数 | QEMU 墙钟 / 退出状态 | 关机前帧回收 | 串口 |
| --- | ---: | --- | --- | --- |
| RV64 | 23/24 | 3211 s / 0 | 257288 → 257288 | 20,579 行，1,289,125 字节，SHA-256 `30ef12c54500fd925893495b38507f19a0256ac86255e98069d9d752b7de6c6c` |
| LA64 | 24/24 | 2784 s / 0 | 257243 → 257243 | 20,354 行，1,274,033 字节，SHA-256 `45d322d628c6856f85d2e17030313458657c264ee45cb3b8ce3234ba327e583a` |

- 结果位于 `logs/remote/run.LHpUHP9S/logs/default-entry.DDqEEnYs/`。同目录保存串口、`*.host-seconds`、`*.status`、工具版本、盘哈希和 LA64 验收 JSON。取回后重算内容哈希并核对两份二进制，任务退出 1，证据取回退出 0。
- 双架构均有完整的命名空间堆、页帧回收记录及 `Gensokyo: shutdown`。每架构 414 次顶层 ELF 均有逐例帧平衡、`live=0`。每架构 LTP 各 164 个 ELF，musl `passed=729`、glibc `passed=731`，两组 `failed=broken=warnings=0`。
- RV64 `lmbench-glibc` 从带宽段继续运行至 900 s 看门狗触发。串口有 START 和超时回执，缺少 END，默认门禁拒绝。RV64 `lmbench-musl`、LA64 两组 `lmbench` 都退出 0 并输出全部 8 档上下文切换结果。对照证据只能定位超时时的阶段，仍需验证具体性能瓶颈或校准行为。
- 两架构的 `cyclictest` 均输出完整组边界，外层脚本随后由 30 s 看门狗回收，这是当前门禁允许的结果。LA64 musl 四个子阶段均报调度参数错误，仍为基线已知问题。LA64 Basic 两套 libc 均 30/32，用例缺口仍为 `mount`、`umount`。

## RV64 复跑 `run.GT73Zp7G`

LA64 首轮关机后，复用校验过的同一源码归档、原盘和二进制。临时服务器运行器以原 `scripts/default-entry-check.sh` 为底稿，把双架构循环收窄到 RV64，并用哈希校验替代 `make all`。运行器 SHA-256 为 `e324c5c0eb0ba601824edf03ca821d011506ff6a83511b859ae9f129de4868bc`，与日志一起取回。QEMU 仍为 1 GiB、单核、只读原盘，每架构宿主上限 3600 s，组预算按原内核执行。两份内核与首轮均逐字节相同。

RV64 复跑 **24/24 组**，墙钟 **2394 s**，QEMU、默认入口门禁、取回均退出 0。`lmbench-glibc` 完整输出结束标记、`exited=0` 与全部 8 档上下文切换结果。最终帧 **257288 → 257288**，命名空间堆平衡，414 次顶层 ELF 均为 `live=0` 且帧平衡。只读盘前后哈希与首轮一致。LTP 两套 libc 的通过、跳过和失败计数与首轮一致；Basic 两组分别有 30/32 个用例通过，只差 `mount` 与 `umount`。

串口位于 `logs/remote/run.GT73Zp7G/logs/default-entry.UpVhVdmw/riscv64.serial.log`，20,523 行、1,284,236 字节，SHA-256 `99ae9fbabaa371bbccbc414643593118be96b442f184c6c82f608049a1e87797`。同目录保存时间、退出状态、镜像校验与验收 JSON。初次 RV64、LA64 和复跑 RV64 的独立对账记录保存在忽略目录 `logs/remote-default-baseline.zYoZCqdZ/`，包含组边界、末尾行号、逐例资源审计、哈希校验和 LTP 汇总。

两个架构本次各有一份按相同源码和 guest 设置完成 24/24 的服务器证据。RV64 首轮超时和复跑通过同时保留，`lmbench` 耗时可重复性仍需定位。最终两份串口中，三组标为成功的 `cyclictest` P8 压测都只有 1 个线程记录到样本，另 7 个 `C=0`。四组的外层脚本都在组结束标记后由 30 s 看门狗回收。服务器门禁通过与这些已知限制同时记录。

原始日志、内核产物和临时运行器留在忽略目录。本轮交付为未提交的阶段文档，无内核、配置、项目脚本改动，无官网重评。
