# LoongArch64 用户态、直映与时钟基线（LA64 Stage 1, 2026-11-24）

2026-11-24，Gemini（Antigravity）按前序[LA64 优先级评估](readv.md)完成 LoongArch64 主线 Stage 1 实现与串行验证，保持 RV64 既有定位 IO、`readv`、LTP 与 `basic` 成果完整未改，未将其外推为 LA64 磁盘或官方评分结果。

## 目标与架构问题

QEMU `loongarch64` `virt` 的物理内存与内核入口存在两个与 RISC-V `virt` 不同的硬件布局约束：

1. 物理 RAM 拆分为低区 `0x0..0x1000_0000`（256 MiB，前 2 MiB 含固件/DTB 保留区）与高区 `0x8000_0000..`（内核物理装载在 `0x8020_0000`），且默认未启用 DMW。
2. 若在 `PGDL` 低半区对低端物理 RAM 保留恒等映射，将与 `[USER_VA_START=0x1000, USER_VA_END=0x4000_0000)` 用户地址窗口直接重叠。

Stage 1 在尽量小的平台隔离边界内打通 LA64 计时、PLV3 整数用户态与 `PGDL`/`PGDH` 分离映射，而不提前改动 RV64 既有恒等策略或引入 LA64 PCI/VirtIO 驱动。

## 核心设计、机制与关键不变量

1. **`PGDH` 高半区直映与 `copy_leaves` 修正（[mm/phys.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/phys.rs)、[mm/paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/paging.rs)、[paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/paging.rs)）**：
   - 定义架构常量 `DIRECT_MAP_BASE`：`loongarch64` 为 `0xffff_8000_0000_0000`，`riscv64` 为 `0`。所有物理访问辅助（`read_u64`/`write_u64`/`zero_identity`/`copy_to_identity`/`copy_from_identity`）、`SharedPage::identity_address`（`virt_to_phys`）与启用分页后的 `RawTables::table_va`、`check_aliases`、`paging-noexec` 探针写页与 `heap::initialize` 均经由 `phys_to_virt`/`virt_to_phys` 统一转换。
   - 激活内核分页时，`PGDH` 建立 `DIRECT_MAP_BASE + dm_start` 对全量物理 RAM 的 `RW`（`U=0`）直接映射；`PGDL` 仅保留 `[USER_VA_END=0x4000_0000, ram.end)` 高区恒等映射及MMIO 设备窗，彻底腾空 `[0x1000, 0x4000_0000)` 用户窗口。
   - **元数据地址约束**：[arch/loongarch64/boot.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/boot.rs) 与 [memory.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/memory.rs) 引入 `METADATA_MIN_ADDR = Some(0x8000_0000)`，保证 `FrameAllocator` 位图位于分页开启前与开启后均保持恒等可达的高区 RAM（即使内核堆因连续分配策略落在低区 `0x219000`，仍通过 `PGDH` 直映安全访问）。
   - **修正 `PageTables::copy_leaves` 高半区翻倍 Bug**：修复 `Format::LoongArch48` 遍历 `slot == 1` (`PGDH`) 时将 `base` 设为 `1 << 47` 导致 L3 索引 `256..511` 重复累加的缺陷，统一以 `base = 0` 遍历后经 `canonicalize` 复制到用户树 `PGDH`，并新增宿主单测 `copy_leaves_preserves_loongarch48_low_and_high_halves` 覆盖 4 KiB/2 MiB `PGDH`、`HIGH_TEST_VA` 与高半区内核映像映射。
2. **无 `$sp` 依赖的软件 TLB Refill（[arch/loongarch64/paging.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/paging.S)、[arch/loongarch64/paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/paging.rs)）**：
   - `loongarch64_tlb_refill` 在 `DA=1, PG=0, IE=0` 物理直接模式下执行，且可能打断 `$sp = 0` 或不可信栈指针的 PLV3 用户代码。改用 `TLBRSAVE (0x8b)` 保存 `$t0`，并用 `#[repr(align(64))]` 静态物理缓冲区 `LOONGARCH64_REFILL_SCRATCH` 保存 `$t1..$t5`，全程不读写 `$sp`。
3. **恒定频率单调时钟（[arch/loongarch64/time.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/time.rs)、[time.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/time.rs)）**：
   - 新增架构无关解码函数 `loongarch_const_frequency(cpucfg4, cpucfg5)`（按 `CCFREQ * (CCMUL / CCDIV)` 校验非零及 `u32` 边界）与宿主单测 `loongarch_const_frequency_decodes_cpucfg_and_rejects_invalid`；运行期以 `cpucfg(4)/cpucfg(5)` 为主、DTB `timebase-frequency` 为回退，通过 `rdtime.d` 读取 64 位单调计数器驱动 `CLOCK` 与非抢占轮询 `wait_until`（实机 QEMU `virt` 观测 `100000000` ticks/s）。
4. **PLV3 整数用户现场与 `SAVE0` Trap 栈切换（[arch/loongarch64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.rs)、[user.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.S)、[trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs)、[trap.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.S)）**：
   - 内核使用 `loongarch64-unknown-none-softfloat`，Stage 1 固定写入 `EUEN = 0` 与 `USER_PRMD = 3`（`PPLV=3`, `PIE=0`），维护 32 GPR + `pc` 的 `UserContext`（Stage 1 不保存 FPU/LSX，用户浮点指令诚实触发 `FPD ecode=15`）。
   - **不变量**：`CSR_SAVE0 (0x30)` 在 PLV0 内核态恒为 `0`，在 PLV3 用户态恒为 `LOONGARCH64_TRAP_STACK + TRAP_STACK_SIZE`（16 KiB）。`loongarch64_trap_entry` 入口原子执行 `csrwr $sp, 0x30`：若换出 `0`（源自 PLV0），立即换回原 `$sp` 在当前内核栈下方压出 304 字节 `TrapFrame`（保证 `trap-nested` 外层帧不被覆盖）；若非零（源自 PLV3），直接切到可信内核 trap 栈并仅将原用户 `$sp` 读出存入 `TrapFrame.registers[3]`，同时从 `LOONGARCH64_USER_ENTRY_CONTEXT` 恢复内核保留寄存器 `$r21` 与 `$tp ($r2)` 并清零 `SAVE0` 后进入 `loongarch64_trap_handler`。
   - **LLVM ASM 约束**：LoongArch64 集成汇编器拒绝 `.size sym, . - sym` 差值表达式（`Size expression must be absolute`），已与现有 `entry.S`/`paging.S`/`trap.S` 对齐省略 `.size`。
   - **系统调用与异常编码**：PLV3 下 `Ecode = 11` 按 `$a7 ($r11)` 与 `$a0..$a5 ($r4..$r9)` 构造 `SyscallRequest` 交由共享 `crate::syscall::dispatch`；返回值写回 `$a0 ($r4)` 并推进 `era += 4` 后 `ertn` 恢复或记录 `UserEvent`/`UserEnd` 后经 `loongarch64_unwind_to_kernel` 恢复内核调用者保存寄存器及 `CRMD`。其它异常（`PIL=1`, `PIS=2`, `PIF=3`, `PME=4`, `PPI=7` 等）记录 `UserFault` 终止切片。
5. **共享运行时去 RISC-V 门禁（[user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user.rs)、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)、[elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/elf.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs)、[main.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/main.rs)）**：
   - `elf::Limits` 按 `TARGET_MACHINE` 默认区分 `EM_RISCV=243` / `EM_LOONGARCH=258`；`syscall::RELEASE` 在 LA64 设为 `"5.19.0-gensokyo-abi+..."`；`process.rs`/`user_elf.rs`/`cpu.rs`/`entropy.rs` 收敛为架构无关 `UserContext` 存取接口，仅将 `disk-elf`/`disk-suite`/VirtIO MMIO 等尚未移植总线保留在 `#[cfg(target_arch = "riscv64")]` 内。
   - **initrd 链接页对齐发现**：LoongArch GNU `ld` 默认 `MAXPAGESIZE = 0x4000` (16 KiB)，若链接脚本以 `. = 0x1000;` 起始则会把 `vaddr = 0` ELF 头折叠进 `PT_LOAD` 触发 `SegmentOutsideUserWindow`。已在 [user-la64.ld](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/user-la64.ld) 采用 `. = 0x4000;` 并在 [la-user-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/la-user-probe.sh) 附加 `-Wl,-z,max-page-size=4096,-z,common-page-size=4096`。

## 双架构差异与明确非宣称边界

- **QEMU 10.0.2 PNX 已知行为**：在 QEMU 10.0.2 `loongarch64` 上执行已映射但无 X 位页面会于进入 `EENTRY` 前触发 `EXCCODE_PNX` 递归 `BADI` 取指。既有 `smoke.sh` 的两项 `loongarch64/paging-noexec` 仍按诚实 `XFAIL` 保留；LA64 `user-probe` 场景 3 显式命名为 `unmapped-exec`（期望 `PIF=3` at `0x4000`），不伪装成已映射 NX 测试。
- **Stage 1 尚未实现范围**：暂无 LA64 用户浮点/向量 (`EUEN != 0`) 上下文保存（留待 Stage 3 按需扩展）、暂无 LA64 PCIe ECAM / VirtIO 块驱动（Stage 2 主线）与 `disk-elf`/`disk-suite`/LA64 原始 `basic` 盘执行、暂无时间中断抢占调度与内核看门狗（`watchdog` 仅 RV64 `disk-suite`）；未重跑 RV64 `basic` 或 LTP。
