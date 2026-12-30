# Phase 54 · 每核陷阱现场与启动中断

本阶段在未提交的 [Phase 53](2026-12-30-phase53-secondary.md) 上继续，保留 51H 暂存快照。目标是在不允许并行用户调度的前提下，让每个 CPU 可独立处理中断，验证特权栈、身份和硬件返回路径。

## 入口与不变量

- 核心实现位于 arch/local.rs、两端 entry.S、secondary.S、trap.S、user.S 和对应 Rust 适配器。仅 smp-boot 分配 CPU_TRAPS，共 8 × 36 KiB。逻辑核 i 的头部位于基址加 i × 36 KiB 加 32 KiB。汇编常量来自 Rust 布局。入口在 Rust 前设置内核 tp，逻辑 0 的编号由清 BSS 初始化，其余编号在通过边界检查后写入。
- 进入用户态前保存内核上下文地址到头部。RV 的 sscratch、LA 的 SAVE0 存放本核栈顶。用户陷入后先保存用户 TLS，凭栈帧地址加帧长找头部，恢复可信的内核 tp。用户传入的 tp 和 sp 都不能用作索引。返回用户时恢复原 TLS。FP 现场仍属于线程，本核只持有当前片的借用、启用和陷入标志。离开片后不得继续解引用。
- 内核读取逻辑编号后选择本核的 current 身份、CPU 计费会话、watchdog 截止时间和采样步长。全局时钟频率及原点保持共享。单字段原子操作不提供跨核快照，详见 [所有权表](../design/single-hart-ownership.md)。
- smp/irq.rs 在物理寻址期间安装临时向量。两端 boot_irq.S 只在内核 tp 已可信、无用户执行时可用，保存 sp、t0 和 t1 到 32 字节栈帧，记录帧地址并确认中断，原样返回。RV 使用 SBI TIME、STIE 和 SSIP，LA 使用 TCFG、TICLR 与 IOCSR。每核要求三次定时器中断，并校验帧顶。该向量不能承接用户陷阱。异常未识别时本核停驻，仍需外部超时监测引导核。
- 每次只有一个未完成的请求，发送前 Release 发布序号，接收端同时检查本核中断计数和 Acquire 读取的序号。回复走相反方向。握手不持锁，只有专用汇编入口在短暂开中断窗口内执行。前 32 轮（普通配置全部 4 轮）副核先执行 WFI 或 idle，其余压力轮询。没有验证多请求并发、IPI 合并、通用短锁依赖或调度唤醒。结束后引导核恢复原向量，副核关闭本地中断并等待 Phase 53 的停机信号。

## 复现

QEMU 10.0.2，容器 8d501be54f4d，Rust nightly-2025-05-20，virt、1 GiB，RV 默认 OpenSBI，LA 直接 ELF。仓库外 ~/os54-run 保留日志、复算脚本及快照。以下命令会替换探针目录的 kernel-rv 和 kernel-la，本次在隔离副本执行。

```sh
make all FEATURES=smp-boot
python3 -B scripts/smp-boot-probe.py --rounds 20
bash scripts/smp-irq-probe.sh
make all FEATURES=contest,smp-boot
bash scripts/dispatch-probe.sh
PTHREAD_PREBUILT=1 PTHREAD_CPUS=8 bash scripts/pthread-probe.sh
QEMU_SMP=4 FP_FEATURES=contest,smp-boot bash scripts/fp-probe.sh
QEMU_SMP=4 FP_FEATURES=contest,smp-boot bash scripts/la-fp-probe.sh
```

## 调试与边界

最初 LA 引导核收到本地定时器后卡在逻辑核 1 的首条回复。检查 QEMU 发现引导核未执行副核 ROM 写 CORE_EN 的指令。安装向量时显式写 IOCSR 0x1004 使能动作 0 后完成同一测试。另将包含原子字段的初始化常量改为 const fn，并将停机确认提前到主动致命异常探针之前，避免这些构建跳过正常停机。异常导致的非预期 panic 不保证完成握手。

副核只执行启动期内核代码。用户态、文件、页表、陷阱快捷入口及任务回收仍由引导核独占。下一阶段先建立不可迁移的线程执行权与页表生命周期协议，再允许两个预装用户任务并行。在此之前禁止副核进入现有 Family。关闭 smp-boot 及依赖它的 smp-irq-probe 可回到默认单核配置。

## 版本与证据

源码摘要沿用 Phase 53 的 `find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum`。摘要未包含 Cargo 特性和脚本。日志目录均相对 ~/os54-run，原始数据不入库。

- 初版 5a536d75977148ba94dd1dc77ed668d1ff8a2860c841f2a0ea5ddb60c995ed0a 的 full54 与 full54smp 各通过两端 24 组，复算为 701.711038 和 701.596977。默认性能盘 perf54、perf54b、perf54c 的中位数为 701.687693。追加的同环境三对复跑 perf54pair* 中，52D 与初版的中位数分别为 701.686309 与 701.681424。全部配对均略低，不能声称没有差异。
- 对照 ELF 发现把整个 static 声明放入宏改变了单核版 CPU 计费、看门狗等符号的排列，RV 的 run_file 长度相差两个字节。此证据不能单独证明分差原因。最终仅让宏生成初始值，单核类型别名直接指向原子类型，保留声明的源码顺序。
- 最终工作区和最终测试目录 kernel/src 摘要均为 18849b71af44a9cf50fb211752bd7a17d0ef28b6d03e53ed8580a13db3ef63ab。默认内核 SHA-256 为 RV c3f28698840ffeddc1b2379ea589f44068c951055c38dd7717125899adb19246，LA 115e88fa9b080d44140b9a66f59b1707fec038abe592f09aad8c59734be14de1。contest,smp-boot 的 RV c6957949bfc1fc74ca553527a4bb0fd99e76c12d116a2aa91763e13f05913c95，LA 3b33c264710e1d22a4d161b98dfab1a3b39a0b39d17051c8b012a67a711d7c1f。四核完整盘和专项验证的这两个内核哈希一致。
- 用 load.py 按 ELF64 程序头比较 PT_LOAD 的物理地址、内存大小、文件字节。最终 contest 对 phase53，性能专用构建对 perf52d，两组两端可执行和可写段均一致。只读段分别相差 10/11 和 32/33 字节，locations.py 与 perf-lines.py 按位置记录的文件名、长度和行号定位到 Rust 源码行变化。此处未宣称 ELF 整文件相同。

## 最终专项结果

- gate-layout 记录 cargo fmt、双向 diff 检查、42 个 Python 回归测试及默认/serial-dispatch 各 404、smp-boot/smp-irq-probe 各 407 个 Rust 库测试。Clippy 以 --config config/cargo.toml --offline --locked --target TARGET --features FEATURES -- -D warnings 对 RV 和 LA 分别检查 smp-boot、contest,smp-boot、contest、smp-irq-probe、user-probe,smp-boot、trap-nested,smp-boot，12 组通过。命令见 gate.sh、check。
- phase54verifyirq/status 和 logs 记录两端 1/2/4/8 核各 20 次多线程 TCG 冷启动，共 160 次。每核三次定时器中断，核号、栈边界、握手和停驻通过。RV 四核覆盖引导 ID 0 至 3，八核观察到 0、2、4、5、6、7。LA 均为 0。压力配置每端各运行一次两核和四核，逐个副核完成 100000 次带序号往返，两端合计 800000 次往返。双方保持不同的临时身份并检查隔离，退出前清除。未运行用户程序来模拟副核压力。
- 四核 user-probe 在两端各执行三轮 12 种场景和两个定向检查。两个嵌套内核故障的内外帧互不重叠，外层内容保留。phase54verify/status 和 logs 记录各端 1/2/4/8 核的 pthread、单核 RAMFS 和管道检查。四核浮点探针检查 32 个浮点寄存器、控制寄存器、fork、异常和超时清理。RV 用户定时器帧 0x80544ee0 加 288 等于本核栈顶 0x80545000，LA 帧 0x805eced0 加 304 等于 0x805ed000。均与启动握手地址吻合。未验证副核用户态 FP、向量寄存器跨核迁移或实板。

## 最终性能盘配对

使用 phase52 的公开判分脚本和相同的性能专用构建流程。每次确认两端各 12 组结束和 392 项名称、基准值匹配。perf54final 的首次独立运行得到 701.666651，未混入配对样本。随后将 52D 和最终版各自同一份双端二进制重复三次，命令与哈希见 perf54match*/out/repeat.sh、status。使用 python3 -B compare.py perf54match* 再运行 python3 match.py。

|配对|52D|Phase 54|差值|
|---|---:|---:|---:|
|1|701.703202|701.678403|−0.024799|
|2|701.690035|701.681885|−0.008150|
|3|701.681236|701.678506|−0.002730|
|两列各自的中位数|701.690035|701.678506|−0.011529|

RV 的中位数为 350.073030 → 350.071524，LA 为 351.620322 → 351.609107。三组总分均低于对照，LA 的 lmbench 分别低 0.02499、0.00733、0.00461。默认版实验没有引入新的可执行指令或可写数据差异。52D 自身的合计极差为 0.021966，样本不足以证明稳定退化，也不能将三次负差抹去或承诺数值零回退。性能盘与完整盘启动工作负载和设备不同，不混合比较。

## 最终完整盘结果

final54/out 与 final54smp/out 分别保留单核默认和四核实验的串口、检查摘要及启动脚本。两端沿用 51H 只读发行盘、virtio-net 用户网络、-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm。四核 icount 验证和多线程 TCG 冷启动分开运行。运行 bash full.sh final54 final54smp 校验串口 SHA-256 和功能结果，再用 python3 -B perarch.py final54:full53 final54smp:full53 查看分项。

|配置|RV / LA 入口检查|双端并行耗时|392 项性能分|按功能 2094 折算|
|---|---|---:|---:|---:|
|Phase 53 默认基线|24 / 24 组|2281 秒|701.714935|2795.714935|
|Phase 54 默认|24 / 24 组|2278 秒|701.715560|2795.715560|
|Phase 54 四核实验|24 / 24 组|2322 秒|701.603883|2795.603883|

两套最终构建均正常关机，所有完整盘的工作负载和资源回收检查通过，功能判分结果与 51H、52D、Phase 53 逐项一致。仍保留基线已有 basic 非零退出和 iperf 内部超时，入口检查不代表每个子程序退出零。默认对 Phase 53 完整盘 RV +0.002739、LA −0.002115，合计约 +0.0006。四核实验对本阶段默认低 0.111677 分，当前仍只有一个 CPU 运行用户任务，未测得并行收益。以上仅为本地复算。
