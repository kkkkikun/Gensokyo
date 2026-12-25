# Gensokyo

**Gensokyo** 是一款面向 **2026 年全国大学生计算机系统能力大赛操作系统设计赛（“OS 内核实现”赛道）**、使用 Rust（`#![no_std]`）从零设计与实现的 **RISC-V 64 / LoongArch 64 双架构统一操作系统内核**。

内核采用单包双架构分层架构与完全离线锁定构建，无需修改官方只读评测磁盘即可同时在 `riscv64`（OpenSBI + Sv39 + VirtIO-MMIO）与 `loongarch64`（EFI/DTB + LA48 四级页表/软件 STLB 重填 + PCIe ECAM VirtIO-PCI）平台上运行完整的 `musl` 与 `glibc` Linux LP64 用户态生态。

---

## 演示视频

> **[TODO：请上传演示视频至百度网盘后替换下方占位链接与提取码]**
> - **百度网盘链接**：`https://pan.baidu.com/s/XXXXXXXXXXXXXXXXXXXXXXX`（待上传填入）
> - **提取码**：`XXXX`（待填入）

---

## 核心交付文档索引

为便于评委快速审阅工程架构、设计取舍、测试证据与 AI 协同过程，核心材料整理如下：

| 评审维度 | 核心文档 | 说明 |
| --- | --- | --- |
| **文档撰写（20%）** | [操作系统设计与分析文档](docs/final-design-report.md) | 统领全局的最终设计报告：系统架构、双架构设计、内存/进程/文件系统/IPC/ABI、性能优化专题、典型排障复盘、测试体系与开源声明 |
| **软件工程规范（20%）** | [文档资产维护指南](docs/documentation.md) · [调试与验证日志](docs/debug-log.md) | 36 个开发阶段的完整设计/排障/验收索引、75 篇专题模块设计文档、175 笔 Conventional Commits 演进记录 |
| **AI 工具说明（10%）** | [AI 工具使用说明](docs/ai-usage-report.md) · [AI 使用原始流水账](docs/ai-usage.md) | 所用 AI 工具与版本、使用目的与环节矩阵、典型提示词模板、协作规范（`AGENTS.md`）与人工审核纠偏闭环 |
| **评测与开源溯源** | [官网成绩对照](docs/performance-scores.md) · [评测环境](docs/evaluation-environment.md) · [参考与开源来源](docs/references.md) | 官网逐轮分项成绩、固定 Docker 镜像摘要、第三方依赖与规范核对清单 |

---

## 官网实测成绩与功能覆盖

截至最近一次已归档官网评测 **Run 18（提交 `11858f2`，Phase 35）**（官方 QEMU 确定性时钟 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）：

- **官网总分**：**`2778.07`**（功能分 **`2094.00 / 2094.00` 全满分**，性能分 **`684.07`**，距榜首参考 `2798.23` 差 `20.16` 分）
- **12 套官方基准 × 双架构 × 双 libc = 24 组全覆盖通过**：`basic`、`busybox`、`lua`、`libctest`（`musl 217/217 × 2`、`glibc 177/179`）、`ltp`（四列合计 **`20,487 passed / 0 failed / 0 broken`**，`ltp-musl = 10,153`、`ltp-glibc = 10,334` 均稳定超过 `10,000` 封顶线）、`unixbench`、`lmbench`、`libcbench`、`iozone`、`iperf`、`netperf`、`cyclictest`（双架构四列全 4 阶段 `'success'`）
- **最新本地进展（提交 `cd2c5d3`，Phase 36）**：已完成纯汇编 Express 系统调用扩展（`stat*`/`pselect6`/`rt_sigaction`/`rt_sigprocmask`/`futex`/8 KiB `write`）、非唤醒时间片解绑与 `GNU_RELRO -> RoVma` 提升。本地确定性 `-icount shift=1` A/B 实测 `lmbench` 再提速 **`+27.5%`**，且通过双架构 24/24 只读官方原盘严格回归（`0 PANIC/TRAP`，`heap`/`frames` 严格平衡）。*（遵循实事求是原则，离线优化比值不冒充官网最终得分，官网最新实测结果待平台出分后另行记录。）*

### 官网分项成绩演进（已核实记录）

| 阶段 / 提交 | 官网总分 | 功能分 | 性能分 | `lmbench` | `libcbench` | `iozone` | `iperf` | `netperf` | `cyclictest` | 关键里程碑 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `c7b28fc` | 448.41 | 448.41 | — | — | — | — | — | — | — | 首个双架构 `basic` + 早期 `ltp` 闭环 |
| `2f5700b` | 2638.09 | **2094.00** | 544.09 | 194.68 | 124.14 | 142.59 | 32.93 | 35.27 | 14.48 | 24 组全覆盖 + 五项功能首次全满分 |
| `764aea4` | 2701.11 | **2094.00** | 607.11 | 232.29 | 134.40 | 154.55 | 36.25 | 37.13 | 12.50 | Lazy FPU、纯汇编 I/O、陷内管道直切、总分破 2700 |
| `c1bacb7` | 2752.03 | **2094.00** | 658.03 | 258.67 | 135.79 | 157.13 | 43.18 | 39.47 | 23.78 | 官网切换 `-icount`，确定性指令数优化 + 256B 拷贝 |
| `2740625` | 2758.37 | **2094.00** | 664.37 | 260.48 | 136.22 | 157.06 | 47.57 | 39.50 | 23.55 | Fat LTO、`opt-level=3`、环回 UDP COW 零拷贝 |
| `f1f10d1` | 2777.62 | **2094.00** | 683.62 | 260.51 | 146.33 | 158.04 | 47.57 | 39.50 | 31.67 | 两级惰性虚存、`Ext4PageCache`、LA64 `cyclictest-musl` |
| **`11858f2`** | **2778.07** | **2094.00** | **684.07** | **261.10** | **146.39** | **158.06** | **47.56** | **39.50** | **31.46** | `SharedFileVma`、`RoSegment`/`RoVma`、COW `read()` |

完整四列分项与历史记录见 [docs/performance-scores.md](docs/performance-scores.md)。

---

## 核心技术架构与亮点

1. **双架构统一内核与严格边界隔离**
   - 共享核心逻辑（`kernel/src/` 共 114 个源码文件、约 9.6 万行 Rust/汇编，定义 198 个 Linux LP64 系统调用常量），架构相关代码全部收口于 `kernel/src/arch/{riscv64,loongarch64}/`。
   - 内核自身均采用纯整数 ABI（`riscv64imac-unknown-none-elf` / `loongarch64-unknown-none-softfloat`），杜绝内核态隐式浮点污染；用户态按需开启硬件标量浮点（RV64 `sstatus.FS` / LA64 `CSR.EUEN.FPE` + `FCC0..7`），实现自适应按需 **Lazy FPU** 与 2 切片迟滞降档。
   - **RV64** 采用 Sv39 三级页表（含内核叶 `G` 全局位、硬件 ASID 与按需 `sfence.vma`）+ VirtIO-MMIO + Goldfish RTC；**LA64** 采用 `PGDL`/`PGDH` 分离的四级 LA48 页表、2 MiB Global MTLB 内核映射、3 寄存器纯汇编软件 STLB 重填（精准 8 KiB 伙伴槽 `invtlb 0x5`）+ PCIe ECAM VirtIO-PCI + LS7A RTC。
2. **两级惰性虚拟内存与写时复制体系**
   - 取消扁平页数组，采用 `AnonVmas`（32 B 合并区间，零预分配承载 64 MiB `PROT_NONE` arena）+ 2 MiB L0 对齐 `PageChunks` + `AuxVmas`（`SharedFileVma` + `RoVma`/`RoSegment`），将 `mmap`/`munmap`/`mprotect`/`fork` 由 $O(N^2)$ 降至块级 $O(1)$/近线性。
   - 家族作用域 4096 槽 4 路顺序组相联 `Ext4PageCache`（16 MiB 帧预算 + 16 页预读 + 8 槽 LRU `RoSegment`），配合双架构 COW `fork`、`GNU_RELRO -> RoVma` 自动提升与 `FilePageBacking::Cow` 零拷贝文件 `read()`，大幅压缩进程派生与文件吞吐开销。
3. **双架构纯汇编 Express 系统调用通道**
   - 在 `trap.S` 中将高频、无阻塞系统调用（常规 RAM 文件 `lseek`/`read`/`write`/`pread64`/`pwrite64`/`readv`/`writev`、`clock_gettime`/`gettimeofday`、`getpid`/`getppid`/`gettid`、`fstat`/`newfstatat`/`statx`、`pselect6`、`rt_sigaction`/`rt_sigprocmask`、无争用 `futex`、`brk`/`mmap`/`munmap`/`mprotect`/`madvise`）前置至调用者保存快路径，避免完整 `TrapFrame` 组装与调度退栈；配合 256 B 展开内存拷贝、64 槽零堆 `.bss` 软件微 TLB 与单核直接 I/O 管道/套接字陷内交接。
4. **分层文件系统与零修改只读原盘兼容**
   - 抽象统一 `VFS` 层，构建 `RootOverlay` 增量命名空间：下层挂载只读 `ext4` 官方评测盘（`.bss` 16 MiB 块缓存 + 8 槽 inode 缓存）与可选第二块 VirtIO 只读 `FAT32` 辅助盘，上层挂载帧池支撑的有界 `RAMFS`（`FilePages::Inline1` 零 `Vec` 单页文件、惰性开放寻址 FNV-1a 目录哈希），结合 `/proc`、`/dev`（`null`/`zero`/`random`/`urandom`/`rtc0`）虚拟文件系统，全程不改动原始评测磁盘任何字节。
5. **完整线程、同步、网络与实时调度子系统**
   - 显式分离 `Process` / `Thread`、`CLONE_THREAD`/`CLONE_SETTLS`、完整信号集与实时信号（含 `SIGRT_32`/`33` 线程取消）、跨进程/私有 `futex`（含 64 位 `futex_waiter_bloom`、`FUTEX_REQUEUE` 与 `robust_list`）、SysV IPC（`shm`/`sem`/`msg`）、POSIX `mqueue`/`timer`、`epoll`/`eventfd`/`timerfd`/`signalfd`/`inotify`/`fanotify`/`pidfd`/`keyring`/AIO、IPv4 环回 TCP/UDP（零拷贝 COW 页翻转流与盒装池化 UDP COW 赠予）与 `AF_UNIX`。
   - 引入 `RT_GUARD_TICKS` 实时护窗、`rt_sibling_slots` 同进程优先级继承提示与单核抢占定时器，保障 `cyclictest` 重载 `STRESS_P8` 下低延迟且全线程满额采样。
6. **确定性资源守恒与严苛工程门禁**
   - 每次用户程序退出均自动审计物理页帧与内核堆守恒（`frames balanced=true`、`heap balanced=true`）；拥有 **379 项 Rust 宿主算法单测**、**36 项 Python 脚本回归**、**6 组双架构 Clippy `-D warnings`**、**20+ 项独立用户态安全探针**（含 `abi-probe` 根堆峰值 `< 1.4 MiB` 与 `pipe-probe` 64 调用公平性）及双架构 24 组官方原盘自动化严格校验器。

---

## 仓库目录结构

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
│   ├── Cargo.toml             # 内核特性开关（default / contest / disk-suite / perf-profile 等）
│   ├── build.rs               # 链接脚本预处理（0x80200000 入口布局）
│   ├── linker.ld.in           # 双架构统一内存段布局模板（RX/R/RW 隔离 + 栈保护页）
│   └── src/
│       ├── arch/              # 双架构硬件层（riscv64/ 与 loongarch64/ 汇编与 CSR/分页/驱动）
│       ├── boot/              # DTB / EFI 启动信息与物理内存区间发现
│       ├── mm/                # 物理帧池、Sv39/LA48 页表、内核堆、两级惰性虚存、Ext4PageCache、DMA
│       ├── fs/                # VFS、只读 ext4、只读 FAT32、帧支持 RAMFS、Overlay、procfs
│       ├── task/              # 线程/进程身份、凭证与能力集、信号状态、资源记账与限额
│       └── *.rs               # 系统调用分发、调度引擎、ELF 加载器、管道/Socket/IPC/同步原语
├── scripts/                   # 离线构建、QEMU 启动、安全探针、ABBA/-icount 性能评测与原盘校验脚本
├── tests/                     # 宿主回归测试（Python 36 项）与独立 C 用户态安全探针源码
├── vendor/                    # 离线闭环第三方 crate 源码与完整原始许可证
└── docs/                      # 总设计报告、AI 说明、视频脚本、75 篇模块设计、36 阶段实证与调试日志
```

---

## 编译与运行指南

### 1. 使用 Docker 环境（推荐，与自动评测平台一致）

```sh
# 构建与比赛平台一致的容器镜像（若拉取教育平台镜像受限，可加 --build-arg BASE_IMAGE=zhouzhouyi/os-contest:20260510）
docker build -t gensokyo-env .

# 完全离线构建双架构内核 ELF（kernel-rv、kernel-la）与辅助 FAT32 镜像（disk.img、disk-la.img）
docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make all

# 运行格式检查、379 项 Rust 宿主单测与双架构 Clippy -D warnings
docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make check
```

### 2. 在已安装工具链的 Linux / WSL 环境中直接构建

前置要求：`rustup` 安装 `nightly-2025-05-20` 及 `riscv64imac-unknown-none-elf`、`loongarch64-unknown-none-softfloat` 目标，以及 `python3`、`qemu-system-riscv64`、`qemu-system-loongarch64`。

```sh
# 1. 一键离线构建双架构 release 内核（默认开启 contest 特性）与辅助盘
make all                          # 生成 kernel-rv、kernel-la、disk.img、disk-la.img

# 2. 单架构无盘启动验证（验证引导、分页、帧分配、堆与正常关机）
make run ARCH=riscv64
make run ARCH=loongarch64

# 3. 挂载只读官方评测盘与辅助盘运行完整 24 组官方套组（示例路径按实际替换）
DISK=/path/to/sdcard-rv.img AUX_DISK=disk.img bash scripts/run.sh riscv64
DISK=/path/to/sdcard-la.img AUX_DISK=disk-la.img bash scripts/run.sh loongarch64

# 4. 工程门禁与回归测试
make check                        # rustfmt --check + 379 项宿主单测 + 双架构 Clippy -D warnings
python3 -m unittest discover -s tests/regression -v   # 36 项脚本与评分解析回归
make smoke                        # 启动/异常/分页权限/堆 OOM 双架构自检与 ELF64 校验
```

> **离线构建保障**：Cargo 配置存放在非隐藏目录 [config/cargo.toml](config/cargo.toml) 并通过 [scripts/prepare-vendor.py](scripts/prepare-vendor.py) 恢复被隐藏文件过滤掉的 `.cargo-checksum.json`，确保在剥离隐藏目录且断网的自动评测环境中也能零差错完成 `make all`。

---

## 开源协议与第三方依赖声明

- **本项目协议**：Gensokyo 原创代码与文档遵循 [Apache License 2.0](LICENSE)。
- **第三方依赖与借鉴声明**（依据技术方案 3.2 节要求，同步详见 [docs/references.md](docs/references.md) 与对应源码文件头）：
  1. **`vendor/virtio-drivers`（v0.7.5，MIT）及其离线依赖闭包**（`bitflags`、`byteorder`、`enumn`、`log`、`proc-macro2`、`quote`、`syn`、`unicode-ident`、`zerocopy`、`zerocopy-derive`）：源码未经修改，完整保留于 `vendor/` 与原始许可证文本，用于 VirtIO-MMIO / VirtIO-PCI 块传输协议；DMA 桥接、PCIe ECAM 发现、设备租约及块缓存由本项目独立实现。
  2. **`kernel/src/fs/ramfs.rs` 文件字节接口改编说明**：基础内存文件读写偏移逻辑改编自 ArceOS `axfs_ramfs v0.1.2`（`axfs_crates` commit `2841e2dd`，作者 Yuekai Jia，选用其 **Apache-2.0** 许可选项，完整许可文本见 [docs/licenses/Apache-2.0.txt](docs/licenses/Apache-2.0.txt)）；原发布包（`axfs_ramfs`、`axfs_vfs`、`axerrno` 及 `spin`/`lock_api`/`scopeguard`）按原字节保留在 `vendor/` 供溯源对照。在此基础上的帧池支撑（`PageSource::Frames`）、有界配额、COW 零拷贝读、`FilePages::Inline1`、惰性 FNV-1a 目录哈希、持久化元数据与扩展属性等均由本项目独立设计与实现。
  3. **规范参考**：开发过程中对照了 RISC-V 特权架构规范、LoongArch 参考手册、Devicetree/PCIe/VirtIO 1.2 规范、Linux v6.12 UAPI/man-pages 与 QEMU v10.0.2 硬件模型定义以核对 ABI 常量与寄存器位域；内核核心子系统均为独立 Rust/汇编实现，未复制 Linux GPL 源码。
