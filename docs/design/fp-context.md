# RISC-V 用户浮点现场设计

2026-11-22。在保持内核自身软浮点（`riscv64imac-unknown-none-elf`、S 态 `sstatus.FS=Off`）不变的前提下，为 RV64 用户态接入完整的 32×64 位浮点寄存器（`f0`–`f31`）与控制状态寄存器（`fcsr`）初始化、陷入保存/恢复、内核出口清理与 `fork` 继承隔离；默认 `contest` 与自检构建全部使用同一套现场结构。

## 策略与取舍

采用**单核确定性全量保存/恢复**（eager full FP context save/restore），而不是按 `sstatus.FS` 脏位做跨进程惰性切换（lazy FPU switching）：

- 每次 `riscv64_enter_user` 显式置 `sstatus.FS=Initial`（`0x2000`），通过 `csrw fcsr, zero` 与 32 条 `fmv.d.x fN, zero` 将硬件 FPU 清零，再将 `sstatus.FS` 复位为 `Initial` 后 `sret`。任何新启动程序都不会继承前一任务的浮点寄存器或 `frm`/`fflags`。
- 每次 `riscv64_resume_user` 置 `sstatus.FS=Clean`（`0x4000`），加载 `UserContext` 中的 `fcsr` 与 `f0`–`f31`（使用 `fld` 保留完整 64 位 IEEE-754 位型及 32 位 NaN-boxing 高位），再把 `sstatus.FS` 复位为 `Clean` 并还原 GPR 后 `sret`。
- 每次从 U 态陷入 `riscv64_trap_entry`，若 `sstatus.FS != Off`，立即将 `f0`–`f31`（`fsd`）和 `fcsr` 写入 `TrapFrame`，随即执行 `csrc sstatus, {sstatus_fs_mask}` 将 S 态 `sstatus.FS` 清为 `Off` 再进入 Rust trap handler。这保证整个 S 态 Rust 仍处于无硬件浮点权限的受控环境，任何内核态意外浮点指令都会立即触发异常而非静默依赖用户现场。
- 若 trap 入口观察到 `sstatus.FS == Off`（所有正常内核 S 态陷入：`trap-illegal`、`trap-breakpoint`、`paging-*`、`trap-nested`），入口**严禁执行任何浮点/fcsr 指令**，改为直接跳转 `.Lskip_fp_save` 并用 `sd zero` 清零 `TrapFrame` 的 FP 槽位。否则 S 态异常会因 `FS=Off` 执行 `fsd` 而触发递归非法指令故障。
- 同片内返回 `.Lresume` 先确认 `sstatus.FS != Off` 后恢复 `fld f0..f31` 与 `fcsr`，再清除 `FS` 第 13 位（由 `Dirty 11` 回到 `Clean 10`）并恢复 `sscratch` 与 GPR 返回用户态。
- 跨片返回内核续点 `riscv64_unwind_to_kernel` 先短暂打开 `sstatus.FS` 并将硬件 `fcsr` 与 `f0`–`f31` 全部清零，随后恢复保存的内核 `sstatus`（含 `FS=Off`）。

取舍理由：本项目当前为单核、非抢占 S 态、每个 `Task` 拥有独立 `UserContext` 值对象的执行模型。全量保存/恢复仅在用户陷入和恢复边界多执行约 33 条内存访存，换取了零跨任务共享物理 FPU 归属状态、零延迟回收竞态，以及内核退出/超时/故障后硬件 FPU 状态的即时擦除。本方案是针对当前单核同步模型的工程选择，不声称相对多核惰性 FPU 切换具有全局性能最优。

## 数据布局、偏移与内存边界

- 内核目标保持 `riscv64imac-unknown-none-elf`（`scripts/check-elf.py` 仍验证 `kernel-rv` 为 soft-float ABI）；仅在 `user.S` 和 `trap.S` 中读写 FP 寄存器/`fcsr` 的指令窗口使用 `.option push` / `.option arch, +f, +d` / `.option pop` 局部启用 F/D 编码，确保 Rust 编译器与普通内核代码不会生成浮点指令。
- `UserContext`（[kernel/src/arch/riscv64/user.rs](../../kernel/src/arch/riscv64/user.rs)）为 `#[repr(C)]`，包含 `registers: [usize; 32]`（偏移 0）、`fregisters: [u64; 32]`（偏移 256）、`pc: usize`（偏移 512）、`fcsr: usize`（偏移 520），编译期断言总大小为 `528` 字节；所有汇编偏移均由 Rust `offset_of!` 注入。
- `TrapFrame`（[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)）为 `#[repr(C, align(16))]`，包含 `registers`、`fregisters`、`sstatus`、`sepc`、`scause`、`stval`、`fcsr`，总大小 `560` 字节（满足 16 字节对齐且 `registers` 保持偏移 0）；所有汇编访问偏移均在 RV64 12 位有符号立即数 `[-2048, +2047]` 范围内。
- `UserEvent`（[kernel/src/user.rs](../../kernel/src/user.rs)）编译期大小断言由 `<= 352` 更新为 `<= 608` 字节，同时增加 `size_of::<UserEnd>() <= 32` 断言，避免终端结果类型膨胀。
- `TRAP_STACK_SIZE`（[kernel/src/arch/riscv64/user.rs](../../kernel/src/arch/riscv64/user.rs)）由 `8192` 增至 `16384`（16 KiB），为 `560` 字节 `TrapFrame` 与 unoptimized `debug` 构建下的 `handle_user_trap` / `UserEvent` / `dispatch_user_syscall` 栈临时副本提供充足余量。
- 进程族 `Family::slots` 的 64 个 `Option<Task>` 槽位在堆上随 `UserContext` 增加共额外占用约 `16.5 KiB`（占 2 MiB 固定堆不到 1%）。`fork()` 按值复制 `parent.context`（仅改子进程 `a0=0` 及可选非零 `sp`），使子进程完整继承 `fork` 时刻的 `f0`–`f31` 与 `fcsr` 并在之后与父进程完全隔离；`Task::stop` / `Family::drop` 在 kernel root 上丢弃 `context`，不持有堆外资源或页表引用。

## 双架构差异与已知边界

- RISC-V：`sstatus.FS`（bits `[14:13]`，`0x6000`）控制用户 F/D 指令可用性；`UserContext`/`TrapFrame` 已覆盖完整 `f0`–`f31`（64 位 `fsd`/`fld` 保留单精度 NaN-boxing 与双精度 bit-pattern）与 `fcsr`。Vector（`VS`）与自定义扩展（`XS`）仍保持关闭；`AT_HWCAP`（auxv key 16）当前仍未下发。
- LoongArch64：内核构建使用 `loongarch64-unknown-none-softfloat`，[kernel/src/arch/loongarch64/entry.S](../../kernel/src/arch/loongarch64/entry.S) 保持 `EUEN=0` 关闭 FPU/LSX/LASX；LA 当前没有用户态切换、ELF 执行或 PCI 块设备链路，因此本阶段仅保持其 `TrapFrame` 与构建/内核回归，不将 RV FP 现场能力计入 LA。
