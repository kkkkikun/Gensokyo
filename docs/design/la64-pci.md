# LoongArch64 PCIe ECAM、VirtIO-PCI 块驱动与只读 ext4（LA64 Stage 2, 2026-11-24）

2026-11-24，Gemini（Antigravity）在[LA64 Stage 1](la64-user.md)基础上完成 LoongArch64 主线 **Stage 2**：在不修改 `vendor/` 与 RV64 既定成果的前提下，打通 QEMU `loongarch64` `virt` 的 DTB PCIe ECAM 解析、`PGDH` 高半区非缓存设备映射、`MmioRegistry` 故障关闭（fail-closed）地址转换、只读 Bus 0 发现、`virtio-blk-pci` 块读取及只读 ext4 遍历/文件读取链路。本阶段保持 `disk-elf`/`disk-suite`/`contest` 仍限于 `riscv64`，不提前宣称 LA64 用户态磁盘执行、LA64 FPU 上下文或官方测试通过率。

## 问题、硬件拓扑与目标边界

QEMU `loongarch64` `virt`（`-machine virt -m 1G -smp 1`，本阶段实测容器环境 QEMU 10.0.2）与 RISC-V `virt`（8 个 `virtio_mmio@10001000..10008000` MMIO 槽位、Legacy MMIO v1）在总线模型和固件配置上存在本质差异：

1. **无直连 `virtio-mmio` 槽位**：磁盘和网卡分别挂接在 PCIe 根桥下的 `virtio-blk-pci`（实测 `00:01.0`）与 `virtio-net-pci`（实测 `00:02.0`，无盘仅网卡时为 `00:01.0`）。
2. **DTB 与物理地址窗口**：实机转储（`without-disk.dtb` / `with-contest-devices.dtb`，各 `1048576` B）确认根节点包含 `/pcie@20000000`（`compatible = "pci-host-ecam-generic"`、`dma-coherent`），运行期 `BootInfo::pci_host` 实测解析为：
   - ECAM 物理窗口：`0x2000_0000..0x2800_0000`（`size = 0x800_0000` = 128 MiB），覆盖 `bus = 0..=127`；
   - 32 位 MMIO BAR 窗口：`mmio32` `pci_start = 0x4000_0000` / `cpu_start = 0x4000_0000`（1:1）、`size = 0x4000_0000`（1 GiB）；
   - 一致性：`dma-coherent = 1`（`host.dma_coherent == true`）。
3. **低半区虚拟地址冲突风险**：用户动态解释器装载基址为 `INTERPRETER_BIAS = 0x2000_0000`，位于 `PGDL` 用户可寻址区间；若在 `PGDL` 对 `0x2000_0000` 做恒等映射，将直接与用户解释器/PIE 地址空间碰撞并违反 `PGDL`/`PGDH` 隔离原则。
4. **`Command=0` BAR 未预分配与 `VIRTIO_F_VERSION_1`**：direct `-kernel` 启动下，QEMU 尚未替 PCI 设备分配最终可用的 BAR 基址；同时现代 `virtio-pci` 设备要求协商 `VIRTIO_F_VERSION_1`（`1 << 32`），但 `vendor/virtio-drivers v0.7.5` 中 `BlkFeature` 截断高 32 位特性位，且 `vendor/` 受 `scripts/prepare-vendor.py` SHA256 锁定禁止修改。

Stage 2 目标是在不修改 `vendor/`、不污染 `PGDL` 用户窗口的前提下，复用既有 64 页有界 `GensokyoHal` DMA 与只读 ext4 实现，将 `virtio-probe`、`block-probe`（含 `block-budget`/`block-timeout`）、`ext4-probe` 与 `ext4-file-probe` 在 LoongArch64 上全部贯通。

## 核心设计与关键不变量

### 1. 有界 DTB `pci-host-ecam-generic` 解析（[boot/mod.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot/mod.rs)、[boot/fdt.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot/fdt.rs)）

- 定义无堆结构 `PciWindow { pci_start, cpu_start, size }` 与 `PciHostBridge { ecam, bus_start, bus_end, mmio32, mmio64, dma_coherent }`，挂入 `BootInfo::pci_host: Option<PciHostBridge>`，并新增 `BootInfo::overlaps_memory_or_reserved(&self, region)` 检查。
- `parse_pci_host_bridge` 仅接受根下深度为 1（`!node.ambiguous && !node.ancestor_translated`）的 `pci-host-ecam-generic` 节点，强制校对子 `#address-cells = 3`、`#size-cells = 2`、父 cells `1..=2`、`reg` 长度匹配且 ECAM 大小不少于 `(bus_end - bus_start + 1) * 0x10_0000`、8 字节 `bus-range`，按 `phys_hi >> 24 & 0x3` 解码 `ranges`（忽略 `1` PIO、各至多一个 `2` `mmio32` / `3` `mmio64`、拒绝未知空间码与溢出）。重复主桥或与 RAM/保留区重叠一律拒绝。
- **验证入口**：宿主单测 `parses_loongarch_pcie_host_bridge_with_and_without_dma_coherent` 与 `rejects_malformed_duplicate_nested_and_overlapping_pci_hosts`。

### 2. 高半区 `PGDH` 设备映射与用户隔离（[mm/paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/paging.rs)、[paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/paging.rs)）

- 固定两块互斥高半区 `PGDH` 窗口（与物理窗口按偏移一一对应）：
  - ECAM：`[0x2000_0000, 0x2800_0000)` -> `LA64_PCI_ECAM_VA_BASE = 0xffff_ff80_0000_0000`（校验 helper：`la64_pci_ecam_va`）；
  - PCI MMIO BAR：`[0x4000_0000, 0x8000_0000)` -> `LA64_PCI_MMIO_VA_BASE = 0xffff_ff80_4000_0000`（校验 helper：`la64_pci_mmio_va`）。
- `KernelPaging::map_pci_window(va, pa, size)` 仅接受经 `la64_pci_ecam_va` / `la64_pci_mmio_va` 验证的地址对，先经 `PageTables::is_range_free` 确认未占用再以 `Permissions::DEVICE` 映射并 `flush()`：
  - **关键硬件位（LoongArch48）**：`U=0`（内核特权独占）、`NX=1`（不可执行）、`MAT=0`（强序非缓存 `entry & 0x30 == 0`），彻底避免普通缓存写合并破环设备寄存器语义，也不经 DMW 裸露访问。
- **用户隔离验证**：`virtio_probe` 在 LA64 下构建用户地址空间并验证 `0xffff_ff80_0000_0000` 对用户不可见且 `map` 拒绝 `OutOfRange`；低地址 `0x2000_0000` 在用户 `PGDL` 中保持未映射，用户空间销毁后全量页框回收无泄漏（如 `virtio-without-disk` `261039`、`block-with-disk` `260962`）。宿主单测：`la64_pci_high_half_windows_encode_device_without_user_access`。

### 3. `GensokyoHal` 故障关闭 MMIO 注册表（[mm/dma.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/dma.rs)）

- 新增静态定容 `MmioRegistry`（`MAX_MMIO_WINDOWS = 8`）与 `register_mmio_window(paddr, vaddr, size)`，强制页对齐、非零长度、防溢出及物理/虚拟区间无重叠加性检查（`MmioWindowError::{InvalidRange, Overlap, Capacity}`）。
- `GensokyoHal::mmio_phys_to_virt(paddr, size)` 改为仅查询已注册窗口，未命中或越界直接 panic，不猜测恒等映射；RISC-V 现有逻辑亦在映射时登记或经同一接口保障故障关闭边界。宿主单测：`mmio_registry_translates_and_enforces_bounds`。

### 4. 只读 Bus 0 扫描器（零 `virtio-drivers` 依赖）（[arch/loongarch64/virtio.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/virtio.rs)）

- `virtio-probe` 仅依赖 `arch/loongarch64/virtio.rs`，通过 `validate_and_map_ecam` 校验 DTB 主桥边界及无 RAM 重叠后映射 `ecam_va`，并以 32 位只读易失读取（`config_read32`）枚举 Bus 0（32 slot × 8 function）与 capability 链表（`PCI_CAP_ID_VNDR = 0x09`，上限 `MAX_CAP_STEPS = 48` 防环/越界）。
- **验证边界**：`la-pci-probe.sh` 对 `virtio-probe` 构建产物显式断言 `! grep -q virtio_drivers kernel-la`，确保发现阶段不拖入驱动库符号。

### 5. VirtIO-PCI 块驱动、BAR 次序与 `FencedTransport`（[arch/loongarch64/block.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/block.rs)）

- **唯一设备与一致性前置**：仅当 DTB 声明 `dma_coherent == true` 且 Bus 0 恰好发现 1 台 VirtIO 块设备时继续；`0` 台报 `BlockError::NoDevice`，超过 `1` 台报 `BlockError::MoreThanOneBlock`（`block-multi-disk` 实测拒绝 2 块盘并停机 panic，不猜测主盘）。
- **`Command=0` BAR 分配时序**：
  1. 用 `PciRoot::new` 枚举所需的 VirtIO-PCI 内存 BAR，从 `host.mmio32` 内按 `max(bar_size, PAGE_SIZE)` 对齐步进分配物理基址并回读校验；
  2. 将 BAR 物理范围映射为 `PGDH` `Permissions::DEVICE` 并调用 `dma::register_mmio_window`；
  3. **在 `Command == 0` 状态下构建 `PciTransport::new::<GensokyoHal>`**（因为 `PciTransport::new` 内部调用 `PciRoot::bar_info` 并向 BAR 写 `0xffff_ffff` 探测长度，若先开启 `Command::MEMORY_SPACE` 会导致瞬时解码地址冲突）；
  4. 执行平台唯一声明检查 `CLAIMED.swap(true, Ordering::AcqRel)`（失败返回 `BlockError::AlreadyClaimed`）后，开启 `Command::MEMORY_SPACE | Command::BUS_MASTER | Command::INTERRUPT_DISABLE` 与 `dbar 0`。
- **`FencedTransport<T>` 与 `VIRTIO_F_VERSION_1`**：
  - 每次 `read_device_features`/`write_driver_features`/`notify`/`set_status`/`set_guest_page_size`/`queue_set` 等设备可见握手前后插入 LoongArch `dbar 0`（`fence_device()`）；
  - 捕获设备返回的 `VIRTIO_F_VERSION_1`（`1u64 << 32`），在 `write_driver_features` 自动保留该位写回（`vendor/` 未修改 1 字节：`Restored vendor inputs: 0`）。
- **现代队列 DMA 账本差异与故障保留**：
  - 现代 VirtIO-PCI 使用 `VirtQueueLayout::allocate_flexible`，为单队列占用 **`2` 页与 `2` 条** `GensokyoHal` 分配记录（RV64 Legacy MMIO 为 `2` 页、`1` 条记录），余下 `14` 条分配额度在 `block-budget` 中可接纳 `11` 个单页 lease 后拒绝第 12 个 `REQUEST_ALLOCATIONS=4` 请求，回收后精确回到 `2 of 64 page(s), 2 live allocation(s)`。
  - 请求提交前校验 `dma::can_serve_request()`；使用单调时钟设定 `REQUEST_TIMEOUT_SECONDS = 2`（2 秒）；超时或 `complete_read_blocks` 校验异常立即转入 `State::Stuck` 并经 `core::mem::forget` 永久保留设备及堆上 `RequestContext`（`512` B data、`536` B context，`6 of 64 page(s), 6 live allocation(s)`，`block-timeout` 实证重开亦被 `AlreadyClaimed` 阻止）。

## 双架构实现对比

| 维度 | RISC-V 64（既有 Stage 基线） | LoongArch 64（Stage 2 新增） |
| --- | --- | --- |
| 总线与发现 | DTB 8 个 `virtio_mmio@10001000..` 槽位，Legacy MMIO | DTB `pci-host-ecam-generic`，只读 Bus 0 ECAM 枚举 |
| 传输协议 | VirtIO-MMIO（1.0 Legacy 布局） | VirtIO-PCI Modern（`PciTransport` + 保留 `VIRTIO_F_VERSION_1`） |
| 虚拟窗口 | 低址恒等设备页表映射（`U=0`, `R/W`, `X=0`, `RSW bit 8` `device`） | `PGDH` 高半区独占偏移（ECAM `0xffff_ff80_0000_0000` / BAR `0xffff_ff80_4000_0000`），`U=0`/`NX=1`/`MAT=0` |
| 内存屏障 | `fence rw,rw` / `io`（`arch/riscv64/block.rs`） | `dbar 0`（`FencedTransport` + BAR/Command 配置后） |
| 队列 DMA 占用 | 64 页中 `2` 页、`1` 条记录（12 个 lease 触发满） | 64 页中 `2` 页、`2` 条记录（11 个 lease 触发满） |
| 探针入口 | `virtio-probe`, `block-*`, `ext4-*` | 同套架构无关探针框架接入（`block_probe` 按架构区分 `QUEUE_RECORDS`） |
| 盘内用户程序 | `disk-elf` / `disk-suite` / `contest` 已打通 | Stage 2 **未启用**，打印 `LoongArch PCI/disk path is not implemented` |

## Stage 2 边界与 Stage 3 接口

- 本阶段**保留不变**：`vendor/`（0 字节修改）、RV64 `basic`/`LTP`/用户态/PCI 与 `smoke` `46 + 2 XFAIL` 基线。
- Stage 2 **未实现范围**（留待 **Stage 3**）：LA64 `disk-elf`/`disk-suite`/`contest` 磁盘程序装载、LA64 用户浮点现场（`EUEN`/`f0..f31`/`fcsr`）、`loongarch64` `basic` 原始盘基线实测。
