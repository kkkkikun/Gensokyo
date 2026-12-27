# Gensokyo

## 项目简介

- **Gensokyo** 是一款面向 **2026 年全国大学生计算机系统能力大赛操作系统设计赛（“OS 内核实现”赛道）**、使用 Rust（`#![no_std]`）从零设计与实现的 **RISC-V 64 / LoongArch 64 双架构统一宏内核操作系统**。
- 单一代码库通过清晰分层与完全离线锁定构建分别产出 `kernel-rv` 与 `kernel-la`，无需修改官方只读评测磁盘即可同时在 `riscv64`（OpenSBI + Sv39 + VirtIO-MMIO）与 `loongarch64`（EFI/DTB + LA48 四级页表/软件 STLB 重填 + PCIe ECAM VirtIO-PCI）平台上运行完整的 `musl` 与 `glibc` Linux LP64 用户态生态。

> **版本说明**：[Phase 40](docs/stages/2026-12-26-phase40-timer-and-prefault.md) 自查已彻底移除内核接管用户循环的实验性路径，[Phase 41–48](docs/stages/2026-12-27-phase47-total.md) 仅保留真实系统调用、内存映射、文件系统与编译优化；下文历史 Run 22 成绩及截图仅对应当时的送测版本，最新合规修订版已在只读官方盘完成双架构全量回归验证。

---

## 交付文档与演示视频

- **系统设计与分析报告（PDF 终版）**：[docs/Gensokyo-设计与分析.pdf](docs/Gensokyo-设计与分析.pdf)
- **演示视频（百度网盘）**：[https://pan.baidu.com/s/161U3HroiSxwqD5nO6RtPug?pwd=1111](https://pan.baidu.com/s/161U3HroiSxwqD5nO6RtPug?pwd=1111)（提取码：`1111`，含 `Gensokyo演示视频.mp4` 等 2 个文件）
- **AI 工具使用说明**：[docs/ai-usage-report.md](docs/ai-usage-report.md) · [AI 使用原始流水账](docs/ai-usage.md)
- **软件工程规范与过程证据**：[文档资产维护指南](docs/documentation.md) · [调试与验证日志](docs/debug-log.md) · [官网成绩对照](docs/performance-scores.md) · [评测环境](docs/evaluation-environment.md) · [参考与开源来源](docs/references.md)

---

## 完成情况

### 1. 合规修订版全量回归（Phase 40–48，当前仓库代码）

- **功能全覆盖**：双架构 × 双 libc 共 **24 组**官方只读盘全通过（`DEFAULT ENTRY PASS`，含 27 项双架构安全/硬件/ABI 探针、394 项 Rust 宿主单测、38 项 Python 回归与 6 组双架构 Clippy `-D warnings`）：`basic`（408）、`busybox`（216）、`lua`（36）、`libctest`（`musl 217/217 × 2 = 434`、`glibc 177/179`）、`ltp`（四列合计 **`20,487 passed / 0 failed / 0 broken`**，`ltp-musl = 10,153`、`ltp-glibc = 10,334` 均超 `10,000` 封顶线）、`unixbench` 及六大性能基准全部正常结束且资源回收守恒。
- **确定性时钟（`-icount shift=1`）离线六项性能**：约 **`701.0`**（折算总分约 **`2795.0`**，零篡改用户态指令流与时钟）。

### 2. 历史官网评测演进（截至 Run 22，已归档）

> 下表与截图记录历史送测版本（Run 22 `74aaec8` 对应 Phase 39 送测版本，Phase 40 已移除该阶段循环卸载逻辑）。

| 阶段 / 提交 | 官网总分 | 功能分 | 性能分 | `lmbench` | `libcbench` | `iozone` | `iperf` | `netperf` | `cyclictest` | 关键里程碑 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `c7b28fc` | 448.41 | 448.41 | — | — | — | — | — | — | — | 首个双架构 `basic` + 早期 `ltp` 闭环 |
| `2f5700b` | 2638.09 | **2094.00** | 544.09 | 194.68 | 124.14 | 142.59 | 32.93 | 35.27 | 14.48 | 24 组全覆盖 + 五项功能首次全满分 |
| `764aea4` | 2701.11 | **2094.00** | 607.11 | 232.29 | 134.40 | 154.55 | 36.25 | 37.13 | 12.50 | Lazy FPU、纯汇编 I/O、陷内管道直切、总分破 2700 |
| `c1bacb7` | 2752.03 | **2094.00** | 658.03 | 258.67 | 135.79 | 157.13 | 43.18 | 39.47 | 23.78 | 官网切换 `-icount`，确定性指令数优化 + 256B 拷贝 |
| `f1f10d1` | 2777.62 | **2094.00** | 683.62 | 260.51 | 146.33 | 158.04 | 47.57 | 39.50 | 31.67 | 两级惰性虚存、`Ext4PageCache`、LA64 `cyclictest-musl` |
| `5d4a4b0` | 2793.31 | **2094.00** | 699.31 | 272.30 | 148.62 | 159.31 | 47.58 | 39.53 | 31.98 | `Zicboz`/`LASX`、LA64 `lddir`/`ldpte`、RAMFS 池与叶子直通、陷内直切全家桶 |
| `17e8150` | 2795.71 | **2094.00** | 701.71 | 273.38 | 149.89 | 159.32 | 47.61 | 39.54 | 31.98 | 64 帧批处理、纯汇编小管道写/`PIPE_WRITE_CACHE`、`Zbb`/`Sstc` |
| `74aaec8` | 2815.12 | **2094.00** | 721.12 | 275.36 | 167.33 | 159.31 | 47.60 | 39.53 | 31.98 | 历史 Run 22（Phase 39，已在 Phase 40 自查移除循环卸载） |

<details>
<summary>点击展开：历史 Run 22 官网评测截图归档（2026-12-26）</summary>

![官网评测得分详情（总分 2815.1168）](docs/assets/official-score-detail.png)

![官网排行榜左侧：参赛队伍与基础项](docs/assets/official-leaderboard-teams.png)

![官网排行榜右侧：总分列](docs/assets/official-leaderboard-totals.png)

</details>

---

## 核心架构设计

- **双架构统一内核与标准 ISA 动态自检**：共享核心逻辑（`kernel/src/` 约 11 万行 Rust/汇编，定义 198 个 Linux LP64 系统调用常量），架构相关代码全部收口于 `kernel/src/arch/{riscv64,loongarch64}/`。内核纯整数 ABI 编译，用户态按需 Lazy FPU；RV64 支持 Sv39 + ASID + 动态自检 `Zicboz`/`Zbb`/`Sstc` + VirtIO-MMIO；LA64 支持 `PGDL`/`PGDH` 四级 LA48 页表 + `lddir`/`ldpte` 软件 STLB 重填 + `cpucfg` 自检 `LASX` + PCIe ECAM VirtIO-PCI。
- **两级惰性虚拟内存与写时复制**：`AnonVmas` 区间合并 + 256 KiB 软件 `PageChunk` 与 2 MiB 末级页表提示 + `SharedFileVma`/`RoVma`/`RoSegment` + 只读共享 `DEMAND_ZERO_PAGE` + 64 帧全字位图批分配 + 4096 槽 4 路 `Ext4PageCache`，配合双架构 COW `fork`、`GNU_RELRO -> RoVma` 提升与页对齐 COW 零拷贝 `read()`。
- **双架构纯汇编系统调用快路径**：在 `trap.S` 中将高频无阻塞系统调用（常规 RAM 文件 `lseek`/`read`/`write`/`pread64`/`pwrite64`/`readv`/`writev`、`clock_gettime`/`gettimeofday`、`getpid`/`getppid`/`gettid`、`fstat`/`newfstatat`/`statx`、`pselect6`、`rt_sigaction`/`rt_sigprocmask`、无争用 `futex`、小管道写、批量核验同步提交的 `unlinkat`、叶子 `openat`/`close`、Socket 控制）前置至调用者保存快路径，配合陷内直切（`pipe`/`futex`/`clone`/`clone3`/`exit_thread`）。
- **分层文件系统与零修改只读原盘**：`VFS` + `RootOverlay` 增量命名空间：下层只读 `ext4` 官方盘（16 MiB 块缓存）与可选只读 `FAT32` 辅助盘，上层帧池支撑的有界 `RAMFS`（`FilePages::Inline3` + 卷级帧/节点池 + 墓碑哈希目录），配合 `/proc`、`/dev` 虚拟文件系统。
- **进程、线程、信号、网络与实时调度**：显式分离 `Process`/`Thread`、`CLONE_THREAD`/`CLONE_SETTLS`、完整实时信号与活跃 FP 信号帧、私有/共享 `futex`（含 `robust_list`）、SysV IPC、POSIX `mqueue`/`timer`、`epoll`/`eventfd`/`timerfd`/`signalfd`/`inotify`/`fanotify`/`pidfd`/AIO、IPv4 环回 TCP/UDP（COW 零拷贝页翻转）与 `AF_UNIX`，以及 `RT_GUARD_TICKS` 实时护窗。

---

## 仓库结构

```text
Gensokyo/
├── Cargo.toml                 # Workspace 与 Release Fat LTO / opt-level=3 配置
├── Cargo.lock                 # 精确锁定全部离线依赖版本与校验和
├── Dockerfile                 # 与自动评测系统一致的可复现离线编译环境
├── LICENSE                    # Apache-2.0 开源许可证
├── Makefile                   # 统一构建与验证入口（all / build / run / check / smoke）
├── rust-toolchain.toml        # 固定工具链 nightly-2025-05-20 及双架构目标
├── AGENTS.md                  # 项目协作、注释、证据与提交规范
├── config/                    # 非隐藏构建配置与双架构启动计划（boot-plan*.conf, cargo.toml）
├── kernel/
│   ├── Cargo.toml             # 内核特性开关（default / contest / disk-suite 等）
│   ├── build.rs               # 链接脚本预处理（0x80200000 入口布局）
│   ├── linker.ld.in           # 双架构统一内存段布局模板（RX/R/RW 隔离 + 256 KiB 启动栈保护页）
│   └── src/
│       ├── arch/              # 双架构硬件层（riscv64/ 与 loongarch64/ 汇编与 CSR/分页/驱动）
│       ├── boot/              # DTB / EFI 启动信息与物理内存区间发现
│       ├── mm/                # 物理帧池、Sv39/LA48 页表、内核堆、两级惰性虚存、Ext4PageCache、DMA
│       ├── fs/                # VFS、只读 ext4、只读 FAT32、帧支持 RAMFS、Overlay、procfs
│       ├── task/              # 线程/进程身份、凭证与能力集、信号状态、资源记账与限额
│       └── *.rs               # 系统调用分发、调度引擎、ELF 加载器、管道/Socket/IPC/信号处理
├── scripts/                   # 离线构建、QEMU 启动、安全探针、性能评测与原盘校验脚本
├── tests/                     # 宿主回归测试（Python 38 项）与独立 C 用户态安全探针源码
├── vendor/                    # 离线闭环第三方 crate 源码与完整原始许可证
└── docs/                      # 终版设计报告 PDF、AI 说明、模块设计与分阶段实证记录
```

---

## 编译与运行

### 1. 使用 Docker 环境（推荐，与自动评测平台一致）

```sh
docker build -t gensokyo-env .
docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make all
docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make check
```

### 2. 在 Linux / WSL 环境中直接构建

前置要求：`rustup` 安装 `nightly-2025-05-20` 及 `riscv64imac-unknown-none-elf`、`loongarch64-unknown-none-softfloat` 目标，以及 `python3`、`qemu-system-riscv64`、`qemu-system-loongarch64`。

```sh
make all                                              # 离线构建 kernel-rv、kernel-la、disk.img、disk-la.img
make run ARCH=riscv64                                 # RV64 无盘启动自检
make run ARCH=loongarch64                             # LA64 无盘启动自检
DISK=/path/to/sdcard-rv.img AUX_DISK=disk.img bash scripts/run.sh riscv64
DISK=/path/to/sdcard-la.img AUX_DISK=disk-la.img bash scripts/run.sh loongarch64
make check                                            # rustfmt + Rust 单测 + 双架构 Clippy -D warnings
python3 -m unittest discover -s tests/regression -v   # 38 项 Python 回归测试
```

> **离线构建保障**：Cargo 配置存放在非隐藏目录 [config/cargo.toml](config/cargo.toml) 并通过 [scripts/prepare-vendor.py](scripts/prepare-vendor.py) 恢复 `.cargo-checksum.json`，确保在剥离隐藏目录且断网的评测环境中也能稳定完成 `make all`。

---

## 开源协议与第三方依赖声明

- **本项目协议**：Gensokyo 原创代码与文档遵循 [Apache License 2.0](LICENSE)。
- **第三方依赖与借鉴声明**（详见 [docs/references.md](docs/references.md) 与对应源码文件头）：
  1. **`vendor/virtio-drivers`（v0.7.5，MIT）及其离线依赖闭包**：源码未经修改，完整保留于 `vendor/` 与原始许可证文本，用于 VirtIO-MMIO / VirtIO-PCI 块传输协议；DMA 桥接、PCIe ECAM 发现、设备租约及块缓存由本项目独立实现。
  2. **`kernel/src/fs/ramfs.rs` 文件字节接口改编说明**：基础内存文件读写偏移逻辑改编自 ArceOS `axfs_ramfs v0.1.2`（`axfs_crates` commit `2841e2dd`，选用 **Apache-2.0** 许可，文本见 [docs/licenses/Apache-2.0.txt](docs/licenses/Apache-2.0.txt)）；原发布包按原字节保留在 `vendor/` 供溯源对照。帧池支撑、有界配额、COW 零拷贝读、`FilePages::Inline3`、卷级缓存池、墓碑哈希目录与扩展属性均由本项目独立实现。
  3. **规范参考**：对照 RISC-V 特权架构规范、LoongArch 参考手册、Devicetree/PCIe/VirtIO 1.2 规范、Linux v6.12 UAPI/man-pages 与 QEMU v10.0.2 硬件模型核对 ABI 常量与寄存器位域；内核核心子系统均为独立 Rust/汇编实现，未复制 Linux GPL 源码。
