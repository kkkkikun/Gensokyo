# 分散向量读与阻塞管道（readv, 2026-11-24）

2026-11-24，Gemini（Antigravity 接手 Codex `positioned-vector-io` 阶段后实现与核验）。所有设计与源码边界经独立复审并实跑验证，开发者未被描述为已独立掌握；不将小批 LTP 主体 `TPASS` 或 `exit=0` 推论为官方评分或完整 Linux 兼容。

## 目标与入口设计

在复用前序[标量定位 IO](positioned-io.md)与[定位向量 IO](positioned-vector-io.md)的基础上，接入 RV64 raw `readv = 65`（[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 加入 `SYS_READV`，经 `SyscallOutcome::File` 在内核 root、`SIE=0`、活动用户借用已清除且单一 hart 的边界服务，不在 trap 内访问后端或持有用户空间引用）。

1. **共享 `iovec` 解析与有界快照（[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs)）**：
   - 提取单一共享校验循环 `Files::for_each_iov`，统一执行 `iovcnt <= 1024`（拒绝负值或越界 `UIO_MAXIOV` 返回 `-22`/`EINVAL`）、`iovcnt == 0` 提前返回 `0`（不解引用表地址）、用户态可读区预检（`-14`/`EFAULT`）、逐 16B 记录长度解析及总长 `<= isize::MAX` 溢出校验（`-22`/`EINVAL`）。
   - 提取 `Files::validate_iovecs`（零堆分配，供写路径与阻塞管道预检复用）与 `Files::snapshot_iovecs`：新增栈内固定 `FAST_IOV = 8` 快照枚举 `IovSnapshot::{Inline, Heap}`，常见不超过 8 个向量完全不分配内核堆；超过 8 且至多 `1024` 个向量时先验证表可读性，再通过 `try_reserve_exact`（失败 `-12`/`ENOMEM`）落盘快照，并在内核 root 服务结束前 RAII 释放。
   - 提前快照的意义与 `preadv` 一致：用户输出缓冲区可能与 `iovec` 表地址别名重叠，先冻结再散射写回可防止前一段拷贝覆写后续向量描述；同时提取共享 `Files::read_node_vectors` 与 `preadv` 共用单次 `<= 4096 B` 短读与逐向量可写预检逻辑，避免代码重复。
2. **普通与虚拟文件共享游标路径（`Files::read_vector_file`）**：
   - 先完成 FD 查表（`-9`/`EBADF`）、读权限检查（只写 `O_WRONLY` 与 `Target::Output` 报 `-9`、`Target::Input` 沿 `read(63)` 策略报 `-95`/`EOPNOTSUPP`）并克隆 `Node` / 读出当前 `description.offset`，随即释放 FD 池借用；目录 `Node` 明确返回 `-21`/`EISDIR`（早于 `snapshot_iovecs` 与 `total == 0` 路径）。
   - 仅当 `total > 0` 时调用 `read_node_vectors`；若已复制 `copied > 0` 字节，再重新取得描叙表借用写回 `description.offset = start_offset + copied as u64`，从而使 `dup`/`fork` 共享游标随实际交付字节推进。
   - **故障前缀边界**：首向量越界/不可写时 `copied == 0`，返回 `-14`/`EFAULT` 且不推进共享游标；后续向量在 `check_writable` 阶段被拦截时保留已完成字节前缀（返回 `Ok(copied as i64)` 并按 `copied` 推进共享游标），不在失败页面残留半截写。
3. **管道阻塞、EOF 与部分消费（`Files::pipe_io` `65` 分支）**：
   - 先验读端方向（写端返回 `-9`/`EBADF`），再在**阻塞或 `EAGAIN` 检查前**调用零堆分配的 `validate_iovecs`：`iovcnt > 1024` / 溢出报 `-22`，非法表报 `-14`，总长 `0` 直接返回 `Ok(0)` 而不触发阻塞或 `EAGAIN`、亦不触碰 `iov_base`。
   - 对非零总长调用 `pipe.peek(&mut buffer[..total.min(CAPACITY)])`：空缓冲且仍有 writer 时返回 `-11`（由外层 `pipe_io` 按 `O_NONBLOCK` 转为 `FileOutcome::Wait` 或直接返回 `-EAGAIN`），阻塞等待期间**零内核堆分配且未消费字节**；空缓冲且无 writer 时立即返回 `Ok(0)`（EOF），同样不触碰 `iov_base`。
   - 当且仅当 `available > 0` 时调用 `snapshot_iovecs` 冻结向量描述并逐向量散射写回；首向量错误返回 `-14` 且不调用 `pipe.discard`（缓冲全量保留）；若前序向量成功后再遇不可写向量，仅通过 `pipe.discard(copied)` 消费已成功拷贝给用户空间的 `copied` 字节并保留后续管道数据，随后返回 `Ok(copied)`（由 [pipe.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/pipe.rs) 宿主测试与 RV 探针双重验证）。

## 安全与明确非宣称边界

- 本阶段零新增 `unsafe` 块、零汇编/trap/页表改动、零新增常驻全局表与 FD 槽位；借用均在事件返回 U 态前结束，仍依赖当前单一 hart、非抢占内核服务及用户私有地址空间（无 `CLONE_VM` / 共享活动页表）假设。
- 暂未支持 `preadv2`/`pwritev2`、`RWF_*` 标志、`O_DIRECT`、console `stdin` 读取、基于管道散射写复用优化之外的设备/套接字读，以及多重错误极限并发下的全部 Linux 细粒度优先级或页内部分 Fault 截断；未新增 `basic` 盘 `vfat` 挂载或设备写能力。

---

## LoongArch 64 用户/PCI 主线优先级评估

结合当前仓库结构（[main.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/main.rs)、[Cargo.toml](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/Cargo.toml)、[kernel/src/arch/loongarch64/](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64)）、时间窗口（距离 2026-12-27 约余 33 天）与实证收益对比：

| 维度 | 继续 RV64 长尾 / `mount` (`vfat`) | 启动 LA64 用户/PCI 独立主线 |
| --- | --- | --- |
| 当前基础 | RV64 历史 `basic` 已 `30/32`（`run.c5e9e64b` 仅余 `mount`/`umount`）；含本轮历史累计已观测 36 个不同 LTP ELF | LA64 仅含 7 个引导/页表/异常处理文件，无用户态进入、`time`、`PCI` 或 `virtio-blk` 路径，`basic`/`LTP` 均为 `0` |
| 与公共内核复用度 | 只增量覆盖 RV 分支细节（或需重写/引入 `vfat` 文件系统与块写栈仅解锁 2 个 `basic` 项） | 框架中页分配/堆/VFS/ext4/ramfs/FD/pipe/shared-VM/process/task/signals/rlimit/accounting/syscall 语义（除微调外约 ~85% 核心逻辑）已架构无关并编译于 LA64，长期只跑 RV 会积压集成风险 |
| 风险与比赛权重 | 双架构要求未对齐是最高风险项；纯靠 RV 堆叠低频长尾系统调用边际收益递减 | 早日让 LA64 打通 `rdtime.d`+PLV3 用户陷入/返回、`PGDL` 用户地址空间与 PCIe ECAM `VirtIO-blk`，可直接解锁整套现成 RV 用户/磁盘/syscall 基建到 LA64 |

**评估结论**：完成本轮 `readv` 收口后，**应将 LoongArch 64 用户态/PCI 主线置于高于继续扩大 RV64 长尾测例或补 `vfat`/`mount` 的最高优先级**，并拆分为三个独立可验证小阶段推进（每阶段固定只做最小聚焦并保留回归边界）：

1. **LA64 阶段 1（计时 + 用户陷入与地址空间）**：在 `arch/loongarch64/` 补齐 `cpucfg`/`rdtime.d` 时钟模块、`user.S`/`user.rs`（PLV3 进入/恢复、16 KiB 内核 trap 栈、系统调用整数编码与通用 `syscall::dispatch` 对接）及 `PGDL` 用户半区映射/TLB 维护，先验证 LA64 `user-probe` 与 `user-elf`（先软件浮点，必要时后续补充 LA64 FP 现场）。
2. **LA64 阶段 2（PCIe ECAM + VirtIO 块驱动）**：核对 QEMU `loongarch64` virt 实际 DTB/PCIe ECAM 配置（不猜测固定地址或 MMIO），接入 uncached PCI BAR 映射与 `virtio_drivers::transport::pci::PciTransport`，逐一打通 LA64 `virtio-probe`、`block-probe` 与只读 `ext4-probe`。
3. **LA64 阶段 3（放开构建门禁与基线对齐）**：解除 `main.rs` 等处的 `#[cfg(target_arch = "riscv64")]` 限制以启用 LA64 `disk-elf`/`disk-suite`/`contest`，按需补齐 LA64 FPU 上下文隔离并首次运行 LA64 原始 `basic` 盘基线；期间既有的 `loongarch64/paging-noexec` QEMU PNX XFAIL 与独立回归仍明确保留边界，不混作通过。
