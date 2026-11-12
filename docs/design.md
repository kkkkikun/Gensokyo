# 第一阶段：物理地址空间中的启动

## 范围

一颗 CPU、关闭中断、不启用分页、不进行动态内存分配。先验证固件/模拟器 → 汇编入口 → Rust → 串口 → 关机这一条路径。此版本不声称具备 Linux ABI 或通过比赛用例的能力。

两个架构共用一个 kernel crate、链接布局、Rust 入口和控制台格式化；架构模块处理入口、异常、UART 地址和关机方式。暂不引入可插拔 HAL trait 或大量 crate。

## 内存布局与不变量

- 两种 QEMU virt 的物理入口均选 `0x80200000`。RISC-V 由默认 OpenSBI 进入 S 态；LoongArch 由 QEMU 直接加载 ELF，在其高内存窗口执行。
- LoongArch 这里使用物理地址，并未使用 `0x9000...` 的直接映射虚拟地址。后续打开 MMU 时需要重新设计虚拟地址布局。
- LOAD 段按 text RX、rodata R、data/BSS/启动栈 RW 划分；目前尚无页表，ELF 标志本身不等于已由硬件执行内核页权限隔离。
- `bss_start..bss_end` 只包含待清零数据。64 KiB 启动栈位于单独段，Rust 清 BSS 时不会清掉正在使用的栈。
- 进入 Rust 前，栈顶符合 ABI 对齐要求，中断关闭。RISC-V 还初始化 gp 并明确关闭分页；LoongArch 设置 PLV0 和直接地址模式。
- 两个可写 usize 探针分别位于 BSS 和带初值的 data 中，通过裸指针 volatile 访问保留实际存储和读写。此处没有并发，不需要原子操作；不能据此将后续并发共享状态改用非原子访问。
- 清零前先确认 BSS 范围包含探针且不覆盖当前启动栈，再把探针写成非零值并读回，执行清零循环后验证结果为零。这样可以排除 ELF 加载器预先清零带来的假通过。data 探针的初值也通过实际内存读取检查。
- 启动时还断言栈大小为 64 KiB、关键地址顺序正确；开发者增加的布局输出保留，便于观察实际地址。
- 控制台直接轮询 16550 UART，无分配、无锁，只允许当前单 CPU 且关闭中断的启动阶段调用。

## 关机与错误

RISC-V 使用 SBI SRST。LoongArch 使用 QEMU virt 的 ACPI GED sleep-control 寄存器。若关机调用返回，CPU 原地停驻，由外部启动检查的超时判定失败。

LoongArch GED 不能携带失败原因；实际镜像中 RISC-V 的主动 panic 也以 QEMU 状态 0 退出。因此 panic 检查同时检查串口中的实际 panic 信息，不能只依赖宿主退出码。普通启动检查则要求状态 0、BSS/data 检查通过、正确的架构标记、成功标记、关机标记以及没有 panic。

清 BSS 后安装 trap vector，内核同步异常可以进入现场记录与关机路径。清 BSS 前、无效栈或保存现场时发生的二次异常仍可能超时。单核多 hart 启动尚未验证，启动脚本固定 `-smp 1`。

启动自检特性 `boot-skip-bss-clear` 故意跳过清零循环，用于证明非零探针会触发 `BSS clearing failed`，不会输出启动成功。它只用于内核自检，不识别比赛程序或伪造测例结果。smoke 结束后重新生成默认特性的正常 ELF。

## 构建与验证边界

工具链固定为镜像内已有的 nightly-2025-05-20，使用预编译的 core 与 compiler_builtins，没有引入第三方 crate。构建不需要 rust-src、不在线安装目标、不下载依赖。

远程任务使用全新源码快照和独立产物目录，共享 target 缓存。当前通过启动日志检查程序是否真正进入 Rust，并用独立 panic 构建检查故障路径。正式比赛前仍需干净缓存重建、实际评测命令和磁盘设备测试。

## 双架构兼容边界

内核自身采用整数 ABI：RISC-V `riscv64imac-unknown-none-elf`、LoongArch `loongarch64-unknown-none-softfloat`。入口明确保持 FPU 关闭。早期代码没有保存浮点现场，不能使用允许编译器生成浮点指令的目标来隐含依赖它。LoongArch 使用官方 soft-float 目标，避免仅关闭 ISA 特性却继续声明 LP64D ABI。

此选择不规定用户态 ABI。以后运行 RV LP64D 或 LA LP64D 程序时，syscall 参数仍通过整数寄存器和用户内存传递；但内核必须正确初始化用户态 FPU 权限，保存/恢复浮点寄存器及控制状态。跨架构的 syscall 参数、结构体和信号帧布局仍需分别核对。引入 C 内核组件时，也必须使用匹配的整数 ABI 构建，不能直接链接用户态硬浮点库。

两个入口目前都链接在物理 `0x80200000`，值分别在 build.rs 的架构分支中定义。在 RV virt 这是 RAM；在 LA virt 是从 `0x80000000` 开始的高内存窗口中的一部分。LA 低地址 RAM 为 256 MiB，超过部分映射到高内存窗口，不能把整个物理内存当作从内核基址开始的一段连续空间。后续需要设备树/启动信息驱动的内存发现与保留区处理。

当前地址只约束物理启动，不固定后续虚拟地址方案。RISC-V 的页表/PTE、TLB 刷新与 LoongArch 的页表配置、直接映射窗口和 TLB refill 路径应各自在 arch 内实现；共同的映射区间和物理页分配策略可以共享。不会将 Sv39 的层数、PTE 位定义或地址掩码当成两架构通用规则。

trap 入口、现场结构与异常寄存器同样分架构实现。QEMU RV 的 VirtIO MMIO 与 QEMU LA 的 PCI 设备发现/传输也属于不同平台路径，不因 UART 已工作而视为已支持块设备。当前模块里的 UART/GED 常量仅适用于 QEMU virt；VisionFive 2、2K1000LA 等实板还需要独立适配，未进行实板兼容性声明。

当前已验证：QEMU 10.0.2、单核、512 MiB / 1 GiB / 2 GiB、release/debug 正常启动；两架构 panic 和 BSS 清零反向测试；最终 ELF 的机器类型、整数 ABI、物理入口和非 W+X LOAD 段。ELF 段检查不等于硬件页权限隔离已实现。尚未验证：MMU、用户态、SMP、设备 I/O 或完整 Linux ABI。

## 第二阶段：致命同步异常

初始化顺序为清 BSS → 安装架构入口 → 输出启动与布局信息。RISC-V 使用 stvec Direct 模式；LoongArch 使用 EENTRY，清 ECFG 选择 VS=0 的统一入口并屏蔽本地中断。全局中断仍关闭。

硬件不会替内核保存全部通用寄存器。两个 trap.S 在有效的当前内核栈上分配 16 字节对齐的现场，先保存所有整数寄存器，再用已保存的临时寄存器读取 CSR，最后将现场指针交给 Rust。原 SP 由现场地址加帧大小还原，保存的不是调整后的 SP。RISC-V 现场包含 sstatus/sepc/scause/stval；LoongArch 包含 ERA/ESTAT/BADV/PRMD/CRMD/ECFG。

两个现场结构均为 repr(C, align(16))，汇编 CSR 偏移和帧大小由 Rust 的 offset_of!/size_of 提供，避免两处分别维护结构布局。GPR 按硬件编号保存，slot 0 为零寄存器，SP 的槽位分别是 RV x2 和 LA r3。结构刻意保留架构差异，没有预设一份用户态/调度通用现场。

Rust 处理器解码异常原因、打印原始 CSR 和全部 32 个 GPR 槽位，随后关机。非法指令、断点的 trap value 不统一称为故障地址：stval 可能表示指令内容，BADV 对不同异常的意义也不同；只有已识别的访存类原因才输出 fault-address，其他原因标记 not-applicable。原始寄存器值始终保留。

公共 AtomicBool 防止进入 Rust 报告后再次递归格式化，二次报告直接尝试关机。它不保护无效 SP、压栈失败、硬件双异常或多核情况；当前没有独立异常栈、用户栈切换、SMP 支持或异常返回指令。Rust panic 仍走独立的 panic_handler，并不冒充硬件异常。

验证使用真实非法指令和 breakpoint，分别覆盖两架构 release/debug。探针在触发指令前写入临时/参数寄存器哨兵，并将原始 SP 复制到另一个 GPR。宿主脚本根据本次构建 ELF 中的触发点符号核对 PC，再校验异常码、全部 GPR 输出、哨兵、原 SP、栈对齐/范围及来源权限态。内核处理器不识别探针名称、地址或哨兵，不为测试走特殊处理路径。

当前尚未测试访存故障地址的实际路径；后续打开分页后用真实缺页完善验证。未启用定时器/外部中断，也没有 sret/ertn 恢复路径，不能宣称已有用户态 syscall 或可抢占调度。
