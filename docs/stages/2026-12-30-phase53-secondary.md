# Phase 53 · 双架构副核上线与停驻

基于 [52D](2026-12-29-phase52-dispatch.md) 未提交工作区，51H 暂存区未动。目标是在 QEMU virt 冷启动时识别引导核并验证其余 CPU 能独立执行、等待和响应停机。仅开启 smp-boot 时生效，默认 contest 不启动副核。

## 执行边界

1. rust_main 独占 BSS 清零、异常入口安装与固件发现。boot/fdt.rs 读取 /cpus 下启用的 CPU，支持一或两个地址单元和零长度单元。boot/topology.rs 以实际引导 ID 为逻辑 0，其他 ID 升序。最多 8 核，缺失引导核、重复或非法 reg、超限都会在分发前中止。仅支持可信固件描述，解析器不校验硬件是否真的存在。
2. smp.rs 在启用分页前逐核启动。两个 arch 子目录的 secondary.S 都在调用 Rust 前检查逻辑编号、选取 16 KiB 专用栈，保持全局中断关闭。副核不走主入口。secondary_main 校验硬件 ID 和 SP 后进入等待。引导核可继续初始化页表、设备和用户任务。
3. RV64 通过 SBI HSM 传递物理入口与逻辑编号，a0 返回硬件 ID。停机采用 SBI IPI，副核本地 SSIE 允许 WFI 唤醒，SIE 保持关闭。LA64 通过 IOCSR 先发邮箱 1 的编号，再按高低顺序发布邮箱 0 的入口，最后发 IPI。副核读取 CPUID，使用 ECFG 的 IPI 位与 idle 等待。寄存器和固件依据见 [参考来源](../references.md)。
4. 每核只走一次 START → PARKED → STOP → QUIESCENT。状态负责内存可见性，IPI 负责唤醒。每次等待上限为平台计数器的两秒，超时或固件错误终止启动。PARKED 表示通过检查且只会运行等待协议，不保证采样瞬间已睡眠。正常关机时副核屏蔽本地唤醒、确认后无限停驻，由引导核复位系统。没有物理断电或 SBI hart_stop。异常关机不等候所有回复。
5. epoch=1 表示一次冷启动只有一个代次。栈、槽和身份在复位前不可复用。具体共享限制见 [所有权表](../design/single-hart-ownership.md)。尚无副核陷阱栈、用户态、迁移、热插拔或并行调度。下一阶段先隔离每核陷阱入口、临时寄存器、身份与时钟状态，再考虑用户任务下发。

## 快照和复现

工作区、远端最终重建与启用副核的测试副本均以仓库根目录执行以下命令，kernel/src 摘要为 b29aad218f95fce8e0bdd823ee50a2b33ce4b4881e3ceb9b5d054541c3a761b7。该摘要不含 Cargo 特性表和脚本。

```sh
find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum
make all FEATURES=smp-boot
python3 -B scripts/smp-boot-probe.py --rounds 20
make all FEATURES=contest,smp-boot
bash scripts/dispatch-probe.sh
PTHREAD_PREBUILT=1 PTHREAD_CPUS=8 bash scripts/pthread-probe.sh
```

工具链 nightly-2025-05-20，测试容器 8d501be54f4d，QEMU 10.0.2，virt、1 GiB。冷启动使用多线程 TCG、无网络、无盘，RV 默认 OpenSBI，LA 直接 ELF。原始证据在仓库外 ~/os53-run。最初测试容器创建的日志目录仅 root 可读，已用只读挂载提取，脚本后续将目录权限设为 0755。验证逻辑不变。

|配置|RV64 内核 SHA-256|LA64 内核 SHA-256|
|---|---|---|
|smp-boot|fce548935d1310902aaaa274756002e3f324c311d150d136d197d84664f5dd2c|beec92f07bf0cd6f99cdf346f474a8df5b74a1d357efb809532c91753c581d8b|
|contest,smp-boot|19c46ec2ce486c9ade20a9af09098b3f365dde416e68a235e7a6e5f02038a975|1fd7fb3e10f3046a5694f3b51e89d089c309ea6a36d4a2eade085978ec0f06bb|
|contest|01b3a4c2d35c888ad2937bdfbc19ac618fe453a591d1426b56e04b843360ab06|a7715f85536d8bb48f3ec2c6f514e53baa0adb26d7dc475275f7ff152e8d3864|

## 验证结果

- phase53smp/status 和 logs 记录双架构 1、2、4、8 核各 20 次，共 160 次冷启动通过。复核引导核、初始化唯一性、编号、栈范围、SP 对齐、停机顺序。最终 RV 四核观察到引导 ID 0 至 3，八核观察到 0、1、3、4、5、6、7。LA 均为 0。
- 两端四种核数各跑一次 pthread，8 份串口再次通过相同的握手检查。RV 八核引导 ID 为 4。验证 clone、TLS、futex、信号与线程退出。单核 RAMFS 和管道探针也通过。所有用户程序仍在引导核执行。
- negative 脚本仅在隔离副本中让逻辑 2 的 start 返回成功而不发启动请求。四核配置的两端均在逻辑 1 已停驻后报告逻辑 2 等待超时。九核均在分发前拒绝拓扑。QEMU 退出码均为 0，因此同时核对 PANIC 信息和缺少 boot ok，见 phase53negative/status 与对应日志。未将注入逻辑写入仓库。
- gate.sh、check 与 gate 记录默认、smp-boot、serial-dispatch 三次 cargo test --lib，分别通过 404、407、404 项。双架构各检查 smp-boot、contest,smp-boot、contest 三种 Clippy 配置，拒绝警告。首次 Python 检查发现 SECONDARY_STACKS 未登记，补充所有权后 40 项通过。cargo fmt 与两种 git diff --check 通过。

## 默认版回归

phase53/out 的 job2-24g-s1.sh 沿用 52D 发行盘、只读设备、单核、icount shift=1,align=off,sleep=off、虚拟 RTC 和 virtio-net。两端各 24 组工作负载及资源回收检查通过，串口 SHA-256 与 summary.json 一致。双端并行墙钟 2281 秒。完整盘启动后只改过默认构建排除的副核代码与注释，phase53final/out/status 中最终干净重建的两个内核与整盘被测二进制逐字节一致。

在 ~/os53-run 运行 python3 -B compare.py full53 和 python3 -B perarch.py full53:full52d。功能结果与 51H 和 52D 相同。392 项性能合计 701.714935，较历史 51H 高 0.011736，较 52D 低 0.010097（RV −0.010889，LA +0.000792）。沿用功能 2094 折算 2795.714935，仅为本地估算。

load.py 与 locations.py 对照 52D 和本阶段默认 ELF。两端加载地址、段尺寸、代码段与可写数据段一致，只读段各有 29 个字节不同，定位到 main.rs、boot/mod.rs 和 boot/fdt.rs 的 Rust 源码位置行号。单轮结果不能排除小幅波动，不能承诺逐项零回退。尚未运行开启 smp-boot 的多核完整盘或实板。回退实验配置只需按默认 FEATURES=contest 重建。
