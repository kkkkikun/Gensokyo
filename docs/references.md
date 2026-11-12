# 参考来源

## 当前启动实现

本阶段由 AI 按模块边界生成最小实现，未引入或批量复制 Starry/Vegar、ArceOS 等内核源码，尚无第三方 crate 依赖。汇编指令、SBI 调用号和 MMIO 常量按平台接口使用；以下材料用于理解和核对。

- 本地 `ref/doc/内核项目初始化指南-T202510213995926.md`：参考启动、链接和早期项目演进顺序；该指南包含的实现与解释仍需独立验证。
- [QEMU v10.0.2 LoongArch boot.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/boot.c)：核对直接加载 ELF、入口和物理地址转换。
- [QEMU v10.0.2 LoongArch virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/virt.c) 与 [virt.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/loongarch/virt.h)：核对机器内存窗口、UART 和 GED 设备。
- [QEMU v10.0.2 generic_event_device.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/acpi/generic_event_device.h)：核对 S5 sleep-control 的位定义。这里只使用硬件接口常量，未复制 QEMU 设备实现。
- [RISC-V SBI specification](https://github.com/riscv-non-isa/riscv-sbi-doc)：SRST 系统复位接口。
- [Rust LoongArch bare-metal targets](https://doc.rust-lang.org/rustc/platform-support/loongarch-none.html)：hard-float / soft-float 目标的 ABI 与内核寄存器使用约束。
- [原工具链 LoongArch 目标定义](https://github.com/rust-lang/rust/blob/6067b3631/compiler/rustc_target/src/spec/targets/loongarch64_unknown_none.rs)：核对原 none 目标的 `+f,+d` 和 `lp64d`；随后在镜像内核对新工具链整数目标的实际 cfg 与 ELF ABI。
- [Linux v6.12 LoongArch CSR 定义](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/include/asm/loongarch.h)：核对 ECFG、ESTAT、ERA、BADV、PRMD、EENTRY 编号及 Ecode/ESubCode 位域；未复制 Linux 异常处理实现。
- [QEMU v10.0.2 LoongArch CPU 定义](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/cpu.h)：核对 INE、BRK 等异常码，与实际 QEMU 输出交叉验证。

指定镜像还包含 Rust、GCC、QEMU 等开发工具，使用版本见 evaluation-environment.md。这些工具不作为本队独立实现的代码贡献。

后续每次引入库或复制/改写源码时，记录具体 URL、commit、许可证、用途、修改范围，并在对应源码保留来源信息。项目代码许可证尚待开发者确定。

## 启动内存与 DTB

- [DTSpec Flattened Format](https://devicetree-specification.readthedocs.io/en/stable/flattened-format.html)：header、reservation map、结构 token、字符串与对齐规则。
- [DTSpec Device Nodes](https://devicetree-specification.readthedocs.io/en/stable/devicenodes.html)：memory 节点及地址/长度 cells。
- [QEMU v10.0.2 boot.h](https://github.com/qemu/qemu/blob/v10.0.2/include/hw/loongarch/boot.h) 与上述 boot.c：EFI 系统/配置表布局、DTB/initrd GUID 和 direct-boot 参数；只使用接口定义，未复制 QEMU 实现。
- [QEMU v10.0.2 virt-fdt-build.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/loongarch/virt-fdt-build.c)：核对 DTB 生成与内存节点；和 EFI initrd 来源分别处理。

区间、DTB 子集解析与位图代码由 AI 按本项目边界实现，并以合成数据及实际 QEMU 交叉验证；仍无第三方 crate 依赖。
