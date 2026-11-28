# 2026-11-27 Phase 3g 普通文件大块读取与 lmbench 定向验证

## 目标与实现

Phase 3f 的 `run.S8NipMjR` 到达 `lat_ctx`，同时 RV64 musl 原盘的 `bw_file_rd` 反汇编表明该程序遇到正数短读时按请求量扣减余量。内核单次 `read(63)` 对普通文件同样使用了 4 KiB 累计上限，输出的标称读带宽可能高于实际。RV64 musl 原 ELF 的 `bw_file_rd_main` 在 512 KiB 子测将单次请求设为 64 KiB。此次保留一页暂存，循环读取普通文件，并把 `lat_ctx` 从整套脚本预算中单独运行。

- `file.rs::read_file` 预取 EOF，传输至多 `MAX_RW_COUNT`，循环按用户页边界分段。公共的 `read_node_chunk` 先校验目标页，再使用 VFS 读取有界内核缓冲并复制到用户页。只把已复制的前缀计入共享打开描述符的偏移，首段故障返回错误。每段检查已有看门狗，后端不能重入 FD 池。零长度或 EOF 返回 0，忽略目标地址。虚拟文件、字符设备、管道、socket 及定位/向量读取保留其原有传输语义。
- RV64 与 LA64 共用 LP64 分发和 VFS，没有架构专有的数据通路。`proc-stat.c` 增加实际 64 KiB RAMFS 读写、内容、dup 共享游标、EOF、非对齐页边界部分 `EFAULT`，以及下层盘跨块读取和定位读游标隔离的探针。
- `scripts/lmbench-probe.sh` 的 `focused` 模式使用同一只读资产并独立分配预算。`lmdd` 建立 1 MiB 临时文件，随后执行两种 512 KiB 文件读子测，各以 `-N 3` 运行。另有 `lat_ctx -P 1 -N 1 -s 32 2` 及原脚本完整 `lat_ctx` 参数，预算分别为 20/60 秒。文件测项的通过要求实测正数结果及退出 0，`lat_ctx` 保留观测性状态。

## 验证与环境

被测源码为 `a9d6fca` 加 Phase 3f/3g 未提交增量。工具链为 `nightly-2025-05-20`，本地 QEMU `9.2.1`，双架构客体各 1 GiB、单 hart。只读原盘为既有 pre-20250615 资产，本地使用与 Phase 3f 验证哈希相同的解压镜像。原盘本地仿真使用 `QEMU_CONTEST_DEVICES=0`，因为本机 QEMU 缺 slirp。远端命令保持默认设备配置。

- `make check` 338 项宿主单测通过，双架构默认及 `contest` Clippy、29 项 Python 回归通过，日志 `logs/phase3g-local-check.log`。RV64 `readv-probe` 的向量、游标、别名、管道、看门狗和回收检查也通过，见 `logs/readv-probe.d76e6062/serial.log`。
- RV64 用原来的 C 探针，日志 `logs/proc-stat.9v2kKf0c/riscv64/serial.log`。本机缺 LA64 交叉 GCC，LA64 改用本地 Rust 原始 ABI 探针验证同类行为，源、链接脚本、目标程序、只读 ext4 夹具和串口均在 `logs/phase3g-la-local.path` 指向的忽略目录。初版 Rust ELF 的代码/只读数据共享一物理页，与内核映射权限冲突。对齐到不同页后通过内核校验并正常运行。
- 双架构均在各自同一只读夹具上对照 Phase 3f `run.5tYIHLNk` 的内核，旧版在 64 KiB 断言退出 99，新版退出 0、未支持调用为 0，帧与根堆平衡。RV64 旧版证据为 `logs/phase3g-old-rv.serial.log`，LA64 旧版为对应目录 `old.serial.log`。
- 新增远端复现命令为 `bash scripts/remote.sh lmbench-focused run.OUXVQt2c </dev/null`。自动审批在进程创建前拒绝本轮未提交源码的 `pthread-check` 上传，理由是目的主机缺独立信任验证，Phase 3f 的批准范围未覆盖新快照。本轮无远端 run ID，未运行远端 `pthread-check`、定向原盘或默认入口。

## 原盘定向结果

复现入口为 `QEMU_CONTEST_DEVICES=0 bash scripts/lmbench-probe.sh <arch> <只读原盘> focused </dev/null`。实际执行在 `logs/phase3g-final-local.DTQYFCnq/` 的隔离源码快照，源码哈希见 `logs/phase3g-final-local-source.sha256`，日志分别为快照内的 `logs/lmbench-riscv64.iBwB05xi/` 和 `logs/lmbench-loongarch64.4Udi8GNi/` 下的 `musl.serial.log`、`glibc.serial.log`。初次本地运行因 QEMU 缺 slirp 未进入来宾，关闭可选竞赛设备后的初版试跑保留了默认重复次数下部分文件子测超时的证据，位于 `logs/phase3g-focused-local.Pb34ESNK/`。

| 架构与 libc | 512 KiB `io_only` | 512 KiB `open2close` | `lat_ctx` 两进程 | `lat_ctx` 原参数 |
| --- | ---: | ---: | --- | --- |
| RV64 musl | 243.96 | 143.64 | 20 秒超时 | 60 秒超时 |
| RV64 glibc | 285.64 | 136.09 | 110.96 µs，退出 0 | 60 秒超时 |
| LA64 musl | 162.11 | 97.22 | 20 秒超时 | 60 秒超时 |
| LA64 glibc | 159.87 | 97.81 | 20 秒超时 | 60 秒超时 |

四组各自的 `lmdd` 和两个文件读子测均退出 0。表中读带宽取原程序 `0.524288` 行的第二列（MB/sec）。原盘前后哈希一致，帧与根堆回收平衡，未支持系统调用为 0。

## lat_ctx 诊断与边界

RV64 musl 在独立两进程用例中也触发 20 秒预算，且 `children=0`。在 `logs/phase3g-ctx-diag.R9rpKsSH/` 的隔离快照中，仅为 RV64 看门狗串口补打陷入时的 PC，得到 `0x6f644`。只读提取原 ELF 的符号和指令显示该地址是 `l_overhead` 校准中的指针追逐循环。相同只读原盘和 20 秒预算下，仅用 BusyBox `env LOOP_O=0` 提供固定循环开销以跳过自动测量，输出两进程时延 `116.99 µs` 并退出 0，三个子进程均被回收。对照数据见 `serial.log` 与 `loop-override.serial.log`。正式探针保持原自动校准，覆盖值和临时内核日志都只用于定位。

后续可独立跟踪 `l_overhead` 的迭代次数与计时样本，区分校准成本与收敛问题。当前证据锁定 RV64 musl 两进程复现的阻塞位置，完整参数与其他超时组合的根因仍待逐项验证。普通文件数据仍经内核缓冲复制，受 EOF、`MAX_RW_COUNT`、后端及看门狗约束。此处文件读数据属于本地 QEMU 测量。
