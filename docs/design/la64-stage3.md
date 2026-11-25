# LoongArch64 用户浮点现场、核心定时器看门狗、`contest` 磁盘链路与 `SYS_statx`（LA64 Stage 3）

后续复审补正：本阶段六轮证据仍保留，但只验证32FPR+FCSR，未覆盖独立FCC0..7；后续已发现并修复FCC跨fork/程序泄露，当前新代码与原快照不同。参见[FCC设计](la64-fcc.md)，本地通过而固定服务器待验收。下文528B是原阶段历史布局，当前UserContext为536B，TrapFrame仍576B。


## 问题与目标

Stage 2 已验证 LA64 DTB PCIe ECAM 解析、高半区 `PGDH` 非缓存窗口、`FencedTransport` VirtIO-PCI 块读与只读 ext4，但 `disk-elf`/`disk-suite`/`contest` 仍保留在 `target_arch = "riscv64"` 门禁之后；同时用户态仍处于 `EUEN = 0` 纯整数模式，且官方/自编译 LoongArch64 用户态（含 `official-basic` 的 `fstat()` 与 `musl`/`glibc` 动态库）因 LoongArch Linux UAPI 移除了 `newfstatat(79)` / `fstat(80)` 而改用 **`SYS_statx` (`291`)**。

Stage 3 目标是在**不修改 `vendor/`** 且保持 PLV0 内核继续使用 **`loongarch64-unknown-none-softfloat`**（`CRMD.IE == 0`、`CSR_EUEN == 0`）的前提下：

1. 建立与 RV64 同等严格的用户态硬件标量浮点上下文（`$f0..$f31`、`$fcsr0`、`CSR_EUEN.FPE = 1`），严禁向量扩展（`SXE`/`ASXE = 0`），并在异常、时钟超时、`RESUME` 与 `fork` 中完整隔离并及时清零。
2. 补齐 LoongArch64 单所有者核心定时器看门狗（[arch/loongarch64/watchdog.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/watchdog.rs)），使不执行任何系统调用的 PLV3 死循环可按期被 `ESTAT.IS[11]` 抢占并回到 [user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs) 回收资源。
3. 将 [block_device.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/block_device.rs) 与 [disk_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_elf.rs) 对接至 LA64 PCI `BlockDevice::open`，全面解除 `disk-elf`/`disk-suite`/`contest` 门禁。
4. 实现通用 Linux **`SYS_statx` (`291`)** 编码与分派，并通过 `la-fp-probe`、`la-disk-suite`、双架构 `contest-boot` 及 `smoke` 回归。

## 核心设计与关键不变量

### 1. PLV0 `softfloat` 隔离与 PLV3 标量浮点（`CSR_EUEN.FPE = 1`）

- **结构布局**：[arch/loongarch64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.rs) 将 `UserContext` 从 `264 B`（`33 * 8`）扩展至与 RV64 对等的 **`528 B`（`66 * 8`）**（`registers: [usize; 32]` + `fregisters: [u64; 32]` + `pc: usize` + `fcsr: usize`）；[arch/loongarch64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs) 将 16 字节对齐 `TrapFrame` 扩至 `576 B` 并补齐 `offset_of!` 编译期断言。
- **即刻失效与零泄露**：与 RISC-V 在 `sstatus.FS` 拥有 `Dirty/Clean/Off` 与 `SPP` 影子不同，LoongArch 的 **`CSR_EUEN (0x2)` 对 PLV0 和 PLV3 同时生效且没有硬件影子位**。为此[trap.S](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.S) 遵循严格时序：
  1. 陷入入口在保存 GPR 与 CSR 后先检测 `CSR_EUEN & 1`；若为 `0`（内核 PLV0/嵌套 trap），跳过全部浮点指令并把 `TrapFrame` FP/`fcsr` 槽位以 `$zero` 清零（`.Lskip_fp_save`），避免递归 `FPD`（`ecode=15`）异常；若为 `1`（PLV3 用户态陷入），使用 `fst.d $f0..$f31` 与 `movfcsr2gr` + `bstrpick.d $t0, $t0, 31, 0` 落帧；
  2. 在 `.Lfp_save_done` 处**无条件执行 `csrwr $zero, 0x2`** 清零 `CSR_EUEN`，保证 PLV0 Rust 处理函数全程在纯软浮点、硬件 FPU 禁用状态下运行；
  3. 仅当需要返回用户态时（`loongarch64_enter_user` / `loongarch64_resume_user` / `trap.S` `.Lresume`），先将 `CSR_EUEN` 置为 `CSR_EUEN_FPE`（`1`：`FPE=1, SXE=0, ASXE=0`），初始化零值或装载 `$fcsr0` 与 `$f0..$f31`，再 `ertn` 降权到 PLV3；
  4. 用户切片终止进入 `loongarch64_unwind_to_kernel` 时，先短暂置 `EUEN=1` 并通过 `zero_user_fp` 擦除物理 `$fcsr0` 与 `$f0..$f31`，随即再度清零 `CSR_EUEN = 0` 后返回内核调用栈。
- **`SXE/ASXE` 禁止与 `FCSR0` 位域约束**：`EUEN` 仅开放 bit 0，任何 128/256 位向量指令在 PLV3 会触发 `SXD`/`ASXD`（`ecode=16/17`，在 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 中映射为 `SIGILL (4)`）。同时注意 LoongArch `FCSR0` 位宽架构约束：bits `[9:8]` 为 `RM`（`0=RNE, 1=RZ, 2=RP(+inf), 3=RM(-inf)`）、bits `[20:16]` 为累积 `Flags`、bits `[4:0]` 为 `Enables`，其余保留位硬件读零；`bstrpick.d ..., 31, 0` 确保高 32 位恒为零。

### 2. LoongArch64 核心定时器看门狗与动态 `LOONGARCH64_USER_PRMD`

- **架构差异与中断路由**：RISC-V 的 S 态时钟中断即便在 `sstatus.SIE = 0` 时也会在 U 态被直接递交；而 LoongArch 的 `CRMD.IE`（bit 2）会同时屏蔽 PLV0 与 PLV3 下的核心定时器中断，且由 `PRMD.PIE` 在 `ertn` 时恢复到 `CRMD.IE`。
- **受控使能不变量**：
  1. 新增原子策略字 [user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.rs) `LOONGARCH64_USER_PRMD`，常态恒为 `USER_PRMD (3)`（`PPLV=3, PIE=0`）；仅当单所有者 `watchdog::arm()` 持锁激活且 `CRMD.IE == 0 && ECFG == 0` 时，暂存 `USER_PRMD | PRMD_PIE (7)`；
  2. 写入 `CSR_ECFG (0x4) = 1 << 11`（仅开放本地定时器 `TI`，外部/IPI 全部保持 `0`）并编程单次模式 `CSR_TCFG (0x41)`（`Periodic=0, En=1`）；由于 PLV0 `CRMD.IE` 始终保持 `0`，内核 Rust 代码与借用绝不会被 IRQ 抢占；
  3. 仅在 `ertn` 进入 PLV3 期间定时器可触发 `ESTAT.Ecode = 0` 且 `IS[11] != 0`，硬件自动清零 `CRMD.IE = 0` 并经 `SAVE0` 切入可信内核栈 `LOONGARCH64_TRAP_STACK`；
  4. [time.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/time.rs) 的 `loongarch_oneshot_tcfg(remaining)` 将单发倒计时限定在最小实现保证位宽 `0xffff_fffc`（32 位 4-tick 对齐）内并在早期唤醒时由 `timer_interrupt()` 无扰重装、在相同 `ERA` 恢复；系统调用 `nanosleep` 的 [arch/loongarch64/time.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/time.rs) `wait_until` 与 [trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs) 系统调用前后边界协同检查 `watchdog::expired()`；
  5. 全部 `csrwr rd, csr` 内联汇编均显式采用 `inout(reg) x => _`，严格匹配 LoongArch `csrwr` 将旧 CSR 写回源 GPR 的指令语义（Stage 3 调试实证修正了 `in(reg)` 导致的寄存器损坏，详见[调试日志](../debug-log.md)）。

### 3. `block_device` / `disk-elf` / `contest` 解锁与 `SYS_statx` (`291`)

- **统一块设备发现入口**：在 [block_device.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/block_device.rs) 抽出 `open_block_device(kernel, info, label)`：`riscv64` 走原有 `find_device` + MMIO `BlockDevice::open(address)`，将 MMIO 专用错误变体收窄到 `cfg(target_arch = "riscv64")`；`loongarch64` 直接走 Stage 2 PCIe ECAM `BlockDevice::open(kernel, info)` 并打印 `pci BDF (bar=...)`。解除 `arch/loongarch64/mod.rs`、`arch/loongarch64/time.rs`、`main.rs`、`cpu.rs`、`entropy.rs`、`heap.rs`、`user.rs`、`user_elf.rs`、`user_probe.rs`、`process.rs` 与 `syscall.rs` 中不必要绑定 RV64 的 `disk-elf`/`disk-suite`/`contest` 门禁。
- **`SYS_statx` (`291`)**：在 [fs/metadata.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/metadata.rs) 实现不依赖宿主对齐的无填充显式字节编码 `statx_bytes`（256 B，`STATX_BASIC_STATS = 0x7ff`，准确填充 `stx_ctime` @ `0x60`、`stx_mtime` @ `0x70` 与 `decode_device` 还原 `stx_dev_major`/`stx_dev_minor`/`stx_rdev_*`）；在 [syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 与 [file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 抽出共享目标解析 `stat_at_target` 并严格检查 `flags`（含 `AT_EMPTY_PATH`、`AT_SYMLINK_NOFOLLOW`、`AT_NO_AUTOMOUNT`、`AT_STATX_SYNC_TYPE`，拒绝双置 `0x6000`）与 `mask` 保留位 `STATX__RESERVED (0x8000_0000)` 返回 `-EINVAL`。无磁盘 initrd 模式（`fs == None`）对路径查表继续诚实返回 `-ENODEV (-19)`，同时完整支持 stdout/pipe 等 `AT_EMPTY_PATH` 描述符查询。

## 双架构差异对照

| 维度 | RISC-V 64 (`riscv64imac-unknown-none-elf`) | LoongArch 64 (`loongarch64-unknown-none-softfloat`) |
| --- | --- | --- |
| 内核 FPU 隔离 | `sstatus.FS`；trap 入口看 `FS != 0`，清回 `FS=Off` | `CSR_EUEN.FPE`（无影子位）；trap 入口看 `EUEN & 1`，无条件写 `EUEN=0` |
| 用户 FCSR | `frm[7:5]`、`fflags[4:0]` | `Cause[28:24]`、`Flags[20:16]`、`RM[9:8]`（`3=RM, 2=RP`）、`Enables[4:0]` |
| 用户向量禁用 | `V` 未实现 (`scause=2`) | `SXE=0`/`ASXE=0`（`ecode=16/17`） |
| 定时器看门狗 | SBI `TIME` + `sie.STIE`（`sstatus.SIE` 可持续为 `0`） | `CSR_TCFG`/`TICLR` + `ECFG.TI` + `LOONGARCH64_USER_PRMD` 限时置 `PIE=1` |
| 磁盘块设备 | MMIO 槽扫描 (`virtio_mmio` / Legacy) | DTB `pci-host-ecam-generic` + VirtIO-PCI (`bar4`, 2-record) |
| 文件元数据调用 | 支持 `79=newfstatat` / `80=fstat` 及 `291=statx` | UAPI 仅保留 `291=statx`（`official-basic` `fstat()` 经此实现） |

## 已知限制与后续工作

1. 本轮 `la-disk-suite` 与 LA64 `contest-boot` 所跑的 7 项 OSComp `basic` 测例（`write`、`getpid`、`uname`、`brk`、`gettimeofday`、`sleep`、`fstat`）由新建辅助脚本 [la-basic-build.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/la-basic-build.sh) 基于只读源码快照 `tests-artifacts/official-basic` 在临时目录自编译（未改动原始快照），并非尚未下载的 `pre-20250615/sdcard-la.img.xz` 预构建盘或官网正式成绩。
2. 全量 32 项 LoongArch64 `basic` 与后续动态 `musl`/`glibc` + `ltp` 在 LoongArch64 上的实测（需先下载并校验 `sdcard-la.img.xz`，同步评估 `sigaction`/`mmap` 动态链接细节及大 ELF 堆开销）留待下一阶段推进。
3. 既有 `loongarch64/paging-noexec`（QEMU 10.0.2 TLB refill 递归 PNX XFAIL）继续诚实保留，不掩盖。
