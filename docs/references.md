# 参考来源

2026-11-24 提交整理 13/13（用户已明确授权commit，未授权push）：功能代码取自历史dirty归档 run.062bb344 / SHA256 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4；提交不倒填历史日期。本次实际验证：make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all；日志 logs/commit-split/validation/13.log。 AI范围：原功能实际贡献按原AI/来源/阶段文档保留；本次提取、审查、验证与提交说明由Codex完成。下文dirty/未授权/旧HEAD均是功能开发当时的历史记录，不描述本次发布状态。

2026-11-24 times/CPU记账：网页工具连接失败后curl取得维护者[times(2)](https://man7.org/linux/man-pages/man2/times.2.html)，忽略副本logs/times-man7.html SHA256 59c25c75027313a30b187caa90c1e612a60c6340a8298371181db75b0ca32153；核对tms四字段、wait过的子/孙累计、USER_HZ、任意过去的返回原点、NULL与EFAULT。直接读已存[Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)的do_sys_times/SYSCALL_DEFINE1(times)（源码SHA e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69），确认自身/子时间分别换算、可NULL、copy_to_user错误不阻止未来查询；不复制Linux实现。采样/账本独立使用本项目已有Frame/Task/Clock/事件机制，无新依赖。原basic源/checker来源沿固定pre-20250615，自己的times.c另列，不替代官方ELF。


2026-11-23 execve：网页工具连接失败后curl读取维护者[execve(2)](https://man7.org/linux/man-pages/man2/execve.2.html)，忽略副本logs/execve-man7.html SHA256 ea744b044227c50f852b8cd6165b5e48ed5c8afecf2258710b5e74b06defd309；核对映像替换、PID保留、FD_CLOEXEC、caught/ignored disposition与FP默认环境。对Linux v6.12 fs/exec.c额外获取返回HTTP429，未作为已读源码或实现依据。实际机制独立复用本仓库ELF/用户页/FD/signal/thread模块，未移植Linux源码、未新增依赖。原basic execve/test_echo源与checker沿用固定pre-20250615来源；自有exec.c及PT_INTERP失败合成夹具明确另列，不冒充官方ELF。


2026-11-23 NOFILE：网页工具失败后curl读取维护者[getrlimit(2)](https://man7.org/linux/man-pages/man2/getrlimit.2.html)（忽略副本SHA23a6b91999ed770f7260aeb763199512080d2b6daf55ebf42e3fb02635b14376），直接检查已保存[Linux v6.12 sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)（e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69）的new copyin/目标解析/do_prlimit更新/old copyout顺序。取得[file.c](https://github.com/torvalds/linux/blob/v6.12/fs/file.c)（b7941baea1a17ce6bedc84fdf7096ecf4963ff0ee65929ed620a6b56401be99b）和[fcntl.c](https://github.com/torvalds/linux/blob/v6.12/fs/fcntl.c)（01474318202dfc2c099d43ae8d41be6037aaf9d26a35f4016e343e146fc5d144）核对FD数字边界、minimum类型/errno与原FD先解析；WSL asm-generic/unistd.h核对163/164/261。仅参考行为，独立在原Task/FD实现，不复制GPL实现或引入依赖。


2026-11-23 getrandom：网页工具连接失败后直接curl取得维护者[getrandom(2)](https://man7.org/linux/man-pages/man2/getrandom.2.html)（忽略副本SHA366f0e7e27c7bd5e361e782bb12ce23215dabcd20ddc505eb91451cda49f7b3d）与[Linux v6.12 random.c](https://github.com/torvalds/linux/blob/v6.12/drivers/char/random.c)（395bb854da12bb40d491dbc129063218b3f45f65bacaa8e21b17a4584bea4d3c），核对flag组合、ready先于import、zero/read与256B约定。只参考行为，未复制GPL代码。读取LTP官方20240524 tag的getrandom01–05原源用于解释原ELF日志；不改case、不声称tag源码与发布ELF逐字节可重建。QEMU v10.0.2 [virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/virt.c)（dfb85521e8186e85d0f7995ed51779a1c9809eee7ef4b644d43d965db6842db1）与[boot.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/boot.c)（ba00203e22a00f4ba6b0a86804b8a622109516c3901198218db6aeb64ff56393）用于核对自定义DTB装载/seed重置路径；自写sanitizer只用于有界probe，未复制QEMU算法入内核。


2026-11-23 ELF 生命周期阶段（Antigravity）：本阶段基于仓库既有内核源码（`user_elf.rs`、`disk_elf.rs`、`mm/heap.rs`、`mm/user.rs`、`mm/paging.rs`、`process.rs`）与实证串口日志推进，未新增第三方依赖或外部源码摘抄；原测例资产沿用既定 `pre-20250615`（`4b40ee92e8b594fb20e3957ebc2f79ad43aca538`）及现有测试脚本。

2026-11-23进程组：网页工具连接失败后用curl直接读取[setpgid(2)](https://man7.org/linux/man-pages/man2/setpgid.2.html)、[setsid(2)](https://man7.org/linux/man-pages/man2/setsid.2.html)及[Linux v6.12 kernel/sys.c](https://github.com/torvalds/linux/blob/v6.12/kernel/sys.c)。忽略副本SHA256依次69a6535022713b483ff702de41ac99ed85203329cc291c708064004ecea94be6、52cbc1904742df69556104f71d3279f93581756579881c85cee8e37be37c7f30、e43eb875410d607ccf91ca00d88433052b58fdae4e4ccdd12c53c458f1ce1d69。另核对既有WSL /usr/include/asm-generic/unistd.h的kill129及setpgid/getpgid/getsid/setsid154–157。核对session/直接子/首领与错误顺序；独立在既有有界TaskTable实现，未复制Linux源码或引入GPL依赖。另直接读取[kernel sysctl文档](https://www.kernel.org/doc/html/latest/admin-guide/sysctl/kernel.html#pid-max)，忽略副本SHA19818c851fa066d05dd8df10875ddd8c0c176b0536540ffb5c3245516c629c71，确认pid_max为exclusive上界，文本来自本项目inclusive MAX_PROCESS_ID+1。


2026-11-23 共享 VM：直接取得维护者 [mmap(2)](https://man7.org/linux/man-pages/man2/mmap.2.html)，忽略副本 logs/mmap-man7-shared.html 的 SHA256 为86675e35754bc15ac0f392afa4a9fe806b7cfa0770b4df2d04092a084b7774df。核对跨映射/文件可见性、关闭 fd、O_RDWR 权限、尾页与整页 EOF/SIGBUS。网页工具连接失败后用 curl 取得全文。未复制文档或 Linux 实现；本项目 Codex 独立编写 canonical page/lease 集成，既有 RAMFS 的 ArceOS 来源与许可保留。当前 EBUSY 长度锁明确非完整 Linux 截断语义。


2026-11-23接手复审：直接读取维护者文档[chown(2)](https://man7.org/linux/man-pages/man2/chown.2.html)、[sigpending(2)](https://man7.org/linux/man-pages/man2/sigpending.2.html)，原文保留忽略的logs/review-*.html，用于核对-1保留、setid位、blocked/ignored/fork pending关系。没有复制其实现代码。fcntl与文件操作是本项目有界FD池/RAM节点的增量，SIGPIPE修正基于Antigravity原SignalState，来源/作者与实际审查贡献分开。捕获handler、非root凭据转换、完整信号与DAC语义未冒称实现。

- **动态链接、`signal`/`clone`/`prlimit64`/`clock` ABI 核对（2026-11-23 `abi-compat` 阶段）**：
  - WSL Linux UAPI 头文件 `/usr/include/asm-generic/unistd.h`（核对 `134 = __NR_rt_sigaction`、`135 = __NR_rt_sigprocmask`、`123 = __NR_sched_getaffinity`、`29 = __NR_ioctl`、`113 = __NR_clock_gettime`、`261 = __NR_prlimit64`、`220 = __NR_clone`、`176 = __NR_getgid`、`54 = __NR_fchownat`、`25 = __NR_fcntl`、`278 = __NR_getrandom`）、`/usr/include/asm-generic/signal.h` / `signal-defs.h`（`SIG_BLOCK`/`SIG_UNBLOCK`/`SIG_SETMASK`、`SIGKILL`/`SIGSTOP`/`SIGPIPE`）、`linux/sched.h`（`CLONE_PARENT_SETTID`/`CLONE_CHILD_CLEARTID`/`CLONE_CHILD_SETTID`/`CSIGNAL`）与 `linux/fcntl.h`（`AT_EMPTY_PATH=0x1000`）。本阶段由项目代码在自有 `fs::procfs`、`task::signal`、`file.rs`、`process.rs` 与 `syscall.rs` 中独立实现，未复制 Linux 或 glibc 源码。
  - 本地交叉库反汇编核对：`riscv64-linux-gnu-objdump` 检查 `/usr/riscv64-linux-gnu/lib/ld-linux-riscv64-lp64d.so.1`（`0x156a8..0x156da` `fstat64` 调用 `newfstatat` `AT_EMPTY_PATH`）及官方运行时 `libc.so.6` 中 `__libc_sigaction`（`0x35b36..0x35ba6`，确认 24 字节 RV64 内核 `struct sigaction` 布局、无 `sa_restorer`）与 `_Fork@@GLIBC_2.34`（`0x92084..0x920c0`，确认 `clone` 传入 `0x0120_0011` 与 `a4=ctid`）。

- **RISC-V 浮点架构与特权级规范（2026-11-22 `fp-context` 阶段）**：
  - *The RISC-V Instruction Set Manual, Volume II: Privileged Architecture* (v1.12)：`sstatus.FS` 字段定义（bits 14:13，`00=Off`、`01=Initial`、`10=Clean`、`11=Dirty`）、`sstatus.SD` 汇总语义与 `sstatus.UXL=2`（bits 33:32，`UXL=64` 常量 `0x2_0000_0000`）。本阶段由 `kernel/src/arch/riscv64/user.rs` 与 `user.S`/`trap.S` 按项目现有 `UserContext`/`TrapFrame` 结构独立实现，未使用外部代码片段。
  - *The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA*：`F`/`D` 扩展 32 个 64 位浮点寄存器（`f0`–`f31`，`FLEN=64`、`fsd`/`fld` 保持双精度及单精度 NaN-boxing 语义）及 `fcsr`（含舍入模式 `frm` 与异常累积标志 `fflags`）。
  - GNU Binutils (`riscv64-linux-gnu-objdump -M no-aliases`)：用于验证 `fp_fork.elf` 实际包含压缩浮点栈指令 `c.fsdsp`/`c.fldsp` 并避免默认反汇编别名显示为 `fsd`/`fld`。
  - LTP 再探针与运行时错误码核对（2026-11-22 `run.364395ce`；**2026-11-23 已纠偏**）：原记录曾把 `exit01` 触发的 syscall `135` 误记为 `rt_sigaction`；已依据 `/usr/include/asm-generic/unistd.h` 纠正为 `134 = rt_sigaction`、`135 = rt_sigprocmask`（`123 = sched_getaffinity`、`29 = ioctl`）。`glibc` 动态链接器报 `libc.so.6: cannot stat shared object: Invalid argument`，最终确认对应 `newfstatat(fd, "", &st, AT_EMPTY_PATH)`。

Pipe ring/阻塞队列接口由本项目AI独立实现，没有导入Linux pipe.c实现。实际核对WSL Linux UAPI `/usr/include/linux/limits.h` 的PIPE_BUF=4096与`/usr/include/asm-generic/signal.h`的SIGPIPE=13，pipe2号59沿用已取得的Linux v6.12 asm-generic/unistd.h；远程pipe.c/limits.h请求遇429未取得，不写成已审该版本实现。初始FIFO/FD/Context所有权沿用本项目已验证接口。

早期LTP资产来自固定pre-20250615原始盘，源tag对应 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，直接读取该ref的ltp-full-20240524/VERSION=20240524、exit01源及tst_res.c；这固定比赛快照，不冒称全部ELF编译参数可由源码推定。exit01源为IBM/Cyril Hrubis等作者的GPL-2.0-or-later，getpid/getppid与库保留各自上游声明；ELF/运行库只用于忽略目录验证资产，无代码复制入内核。原始ELF SHA三次探针独立对比全部相同，解释器文件名适配与派生子集FS明确记录，见stages/2026-11-22-pipes.md。trap值的objdump解码是独立指令编码实验，不冒充完整ELF PC关联反汇编。

新增增量命名空间 `kernel/src/fs/overlay.rs` 与跨组用户探针由Codex在现有有界RamFs/Node接口上实现，没有复制Linux OverlayFS或其他内核实现；RAM文件字节行为的原ArceOS来源/许可继续适用，不能将增量层独立设计等同于全部文件系统独立原创。架构差异与未引入copy-up/whiteout边界见design/root-namespace.md。

可写syscall的号码与open标志直接核对Linux v6.12 [asm-generic/unistd.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h)（SHA256 aec51e459e2b113bcf8e16c99be09d5384fe3f4fa4a16100dfe0e71dbc0e172a）及[fcntl.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/fcntl.h)（0908276bc4c3da9314d4986bd07c19f9ce8f403f602d40a8be0599249db95515）；原文留在忽略logs目录，未复制Linux实现。可写frontend/自有用户probe与原RAMFS来源区分，有限语义见design/writable-files.md。

新增适配 `kernel/src/fs/ramfs.rs` 的文件字节行为来自下述axfs_ramfs 0.1.2 `file.rs`（Yuekai Jia，选择Apache-2.0），代码位置保留来源；新增有界分配/所有权/元数据与VFS挂载为本项目AI辅助适配，具体差异见design/bounded-ramfs.md。vendor原包保持不变，不把改写适配的结论倒记为原包具备的能力。

## 2026-11-22：官方参考家族 RAMFS 组件

已直接阅读用户给出的ref/doc/ref-info.md（2025材料），据此评估复用；不将其解释为全部本届条款已核实。[axfs_crates](https://github.com/arceos-org/axfs_crates/tree/2841e2dd7ef131cc98d465863f7b3badeb72907e) 的axfs_ramfs/vfs0.1.2、[axerrno0.1.0](https://github.com/arceos-org/axerrno/tree/fc9676b267e9dddd89d65720403e24d420928cc9)选择声明中的Apache-2.0；spin0.9.8 MIT、lock_api0.4.14和scopeguard1.2.0保留原MIT/Apache声明。直接下载static.crates.io原发布包，全部源码保持原字节；六包版本/包SHA/源commit/声明见[锁定清单](ramfs-import-manifest.json)。标准[Apache许可全文](https://www.apache.org/licenses/LICENSE-2.0.txt)另附docs/licenses，不冒称发布包本来带该文件。新Cargo目录校验清单覆盖归档全部文件、package为原归档SHA，隐藏原文件按字节备份；没有删除校验项或修改上游源码掩盖差异。设计/边界见design/ported-ramfs.md。

## 2026-11-22：线程登记 ABI

核对Linux v6.12原始源码：[futex/core.c](https://github.com/torvalds/linux/blob/v6.12/kernel/futex/core.c)（robust/owner-death/pending/2048上限，SHA256 cf4b088c8b18e5d3cc9d33d52cd38326f5ff7ca1d23a979c6a0e3b5261b8e40e）；[futex/syscalls.c](https://github.com/torvalds/linux/blob/v6.12/kernel/futex/syscalls.c)（登记/查询/长度先写，e06a96ec7d945a2afbbc2d71af0c39ca27a84030f9d1377b4f33aec3af2c36b9）；[fork.c](https://github.com/torvalds/linux/blob/v6.12/kernel/fork.c)（set_tid_address和mm_release仅mm_users>1存零，90342b5b1d7708052564b95a8855a19b3925fe0d1c3f018b472dc66045328433）。下载原文在忽略logs目录；独立Rust实现核对行为，未复制C代码，未支持共享futex或PI同步。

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

## 分页与 TLB

- [RISC-V Privileged Architecture，Supervisor](https://docs.riscv.org/reference/isa/priv/supervisor.html)：Sv39、PTE、satp、规范地址和 SFENCE.VMA；本实现使用整数目标支持的 Sv39 基础机制，不引入可选 PBMT 扩展。
- 上述 Linux v6.12 LoongArch CSR 头文件：核对 PGDL/PGDH/PGD、STLBPS、TLBRENTRY、TLBRBADV/ERA/ELO/EHI、DMW 和 ELO 的 NX/NR/MAT 位；仅按接口编码，没有复制 Linux 页表或重填实现。
- [QEMU v10.0.2 LoongArch tlb_helper.c](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/tcg/tlb_helper.c)：核对页对填充、PS、NX/NR、缺页/修改异常的实际模拟行为。
- [QEMU v10.0.2 LoongArch cpu.c](https://github.com/qemu/qemu/blob/v10.0.2/target/loongarch/cpu.c)：核对 LA464 地址位宽、异常进入与 BADI 更新。实际 NX trace 与 `loongarch_cpu_do_interrupt` 中 `cpu_ldl_code(env, env->pc)` 在进入 EENTRY 前再次触发 NX 的路径对应，记录为固定环境的已知失败。
- [Linux v6.12 LoongArch tlbex.S](https://github.com/torvalds/linux/blob/v6.12/arch/loongarch/mm/tlbex.S)：查阅其 refill 使用原生 CSR/指令的边界；本项目采用自有四级软件遍历与当前恒等栈保存，没有复制该汇编实现。

页表算法、物理表存储、重填汇编与测试由 AI 按本项目边界编写。以上为规范与实现行为核对，不将第三方系统实现归为本项目贡献，未新增第三方源码依赖或修改比赛镜像。

## 帧所有权与内核堆

- [Rust GlobalAlloc](https://doc.rust-lang.org/core/alloc/trait.GlobalAlloc.html)：核对 Layout、null、配对释放、禁止 unwind 与分配器重入约束。实际采用固定 nightly，dev/release 保持 panic=abort。
- [Rust alloc_error_handler](https://doc.rust-lang.org/unstable-book/language-features/alloc-error-handler.html)：no_std 全局分配失败处理入口；使用镜像已有目标的标准 alloc crate，没有引入第三方堆分配器。

连续页算法、FramePool/OwnedFrames、arena 空闲链表、锁适配与测试由 AI 按本项目不变量实现，没有复制第三方 allocator 源码。引用标准库 API 不等于独立实现 Box/Vec，其存储由本项目 GlobalAlloc 提供。

## 官方测例材料（外部快照，不入 Git）

- [oscomp/testsuits-for-oskernel](https://github.com/oscomp/testsuits-for-oskernel)：全国大学生操作系统比赛官方测例仓库。本地已有检出，可用 ref `origin/pre-2025` = `8b58dd16d26d30f7c74d48d5832d870d3051b703`；后续固定对象提取的外部快照用于服务器构建。该 ref 的 `basic/` 是本次材料集合，`scripts/basic/basic_testcode.sh` 为整组入口，`basic/user/src/oscomp/test_runner.py` 与各 `*_test.py` 为官方判分脚本。当前只实际执行其中write，未运行整组入口。
- 用途与范围：仅作为**外部测试材料**引用，不复制其实现代码到本项目内核。11月13日基线盘点时尚未提取/构建，后来从固定对象提取到忽略的tests-artifacts，并上传服务器快照构建和通过initrd运行；第三方源码、检查器、ELF不入本项目Git。实际过程见ELF阶段记录。
- 授权状态：仓库根目录未见 LICENSE 文件，`basic/` 的授权未在本地材料中确认；引入前需补充记录来源、版本与用途。
- 官方 basic 用户程序的 ABI 事实（`ecall` + `a7` 系统调用号、`a0..a5` 参数、入口 `0x1000`、LP64D 硬浮点、初始栈 `sp[0]=argc`）来自该 ref 的 `basic/user/lib/arch/riscv/{crt.S,user.ld,syscall_arch.h}` 与 `basic/user/lib/syscall.c`，以及基于 musl riscv64 通用系统调用号的 `basic/user/lib/arch/riscv/syscall_ids.h.in`（该文件自述基于 <https://git.musl-libc.org/cgit/musl/tree/arch/riscv64/bits/syscall.h.in>）。

## 受限 RV 用户态机制

RV 权限位、ecall、sscratch、sret 等接口沿用上文 RISC-V 特权架构来源；write/exit 号与负错误值对应已有官方测例 ABI 材料。用户地址空间、陷入栈契约、局部 syscall 派发和自写探针由 AI 按本项目现有内存机制编写，没有复制第三方内核或新增 crate。实际代码、审查修正及证据见 design/user-mode.md；该机制阶段尚未运行官方ELF，后续结果见下节。

## 静态 ELF 与官方 write 实跑

测试源固定对象为上文`8b58dd16d26d30f7c74d48d5832d870d3051b703`，提取树摘要`3f32a3eb585d26a571296d455f2b9cb45638b63e054e119141f79e3bcbdcc907`。上游CMake、CRT、链接脚本、write源码和write_test.py/test_base.py作为外部测试材料保留；执行的适配C仅通过LINK_FLAGS增加`-static -no-pie -Wl,--build-id=none`，未修改测试逻辑或检查器。产物摘要`eb510ba1fa2ec7429007d040ee20713953051de2d0adea57ee1124a0280f686b`，原A/B产物拒绝与对照也保留。授权信息仍按本地所见如实记录，未凭公开仓库推断可任意再分发。

库内字节验证器、布局计算、装载器与检查器调用适配由AI按本项目边界编写，没有复制第三方内核实现；适配器直接import未修改的官方checker，不把其判定逻辑称为本项目原创。完整当前范围、构建/源码差异、服务器日志及限制见design/elf.md与ELF阶段记录。原始测试源码/产物/日志在忽略目录和远端快照，不入Git。

## 时间与 nanosleep 的核对材料

固定官方对象的basic/user/include/stddef.h、lib/syscall.c、src/oscomp/sleep.c和sleep_test.py用于核对字段、调用号与原checker；未修改或将它们复制为内核实现。get_time单位毫秒、sleep(1)仅要求差值>=1毫秒的限制来自直接读取该源。DTB时基与RV time CSR沿用上文规范/已有FDT解析，换算、轮询与定向探针由AI按项目约束实现。没有新增crate/第三方驱动，时间来源不是主机RTC。当前实际六例与完整快照/命令见接续阶段，原始源码/ELF/日志继续排除于Git。

## 块设备候选（尚未引入）

Codex直接读既有../ax-pci/vendor/virtio-drivers：Cargo版本0.7.5、repository rcore-os/virtio-drivers、MIT LICENSE、.cargo-checksum.json的package摘要d6a39747311dabb3d37807037ed1c3c38d39f99198d091b5b79ecd5c8d82f799；此package字段不是本地整树已独立校验的承诺。Hal/mmio/queue/blk只用于设计审查，当前没有复制进内核或新增依赖。选择、修改与离线闭包将在真正引入时另记，不能把参考系统vendor整体作为项目原创。旧ref/doc/oscomp.md仅作设备布局/构建问题索引，不作为本届参数确认。

## 2026-11-15：实际引入的离线VirtIO闭包

来源为用户既有../ax-pci/vendor副本，外部包元信息指向crates.io与各包repository；本项目只复制以下闭包到vendor，不引入axdriver/ArceOS骨架/ext4库。Codex独立核对695个登记文件均匹配各自.cargo-checksum.json，package摘要与Cargo.lock一致。没有修改库源码；未重新下载发布包验证远程真实性，锁定包摘要完整保留在Cargo.lock，不在此重复抄写11条长值。

| 包 | 版本 | Cargo声明许可证 | 登记文件数 |
| --- | --- | --- | --- |
| virtio-drivers | 0.7.5 | MIT | 35 |
| bitflags | 2.11.0 | MIT OR Apache-2.0 | 60 |
| byteorder | 1.5.0 | Unlicense OR MIT | 13 |
| enumn | 0.1.14 | MIT OR Apache-2.0 | 10 |
| log | 0.4.29 | MIT OR Apache-2.0 | 22 |
| proc-macro2 | 1.0.106 | MIT OR Apache-2.0 | 32 |
| quote | 1.0.45 | MIT OR Apache-2.0 | 34 |
| syn | 2.0.117 | MIT OR Apache-2.0 | 105 |
| unicode-ident | 1.0.24 | (MIT OR Apache-2.0) AND Unicode-3.0 | 23 |
| zerocopy | 0.7.35 | BSD-2-Clause OR Apache-2.0 OR MIT | 291 |
| zerocopy-derive | 0.7.35 | BSD-2-Clause OR Apache-2.0 OR MIT | 70 |

各包许可证/版权文本随源码保留，Unicode数据附加许可也保留；不把第三方协议/宏代码写成本项目原创。引入目的为复用MMIO/PCI传输与VirtQueue/VirtIOBlk，当前feature仅编译，HAL/设备操作尚待实现。服务器实际离线结果run.rPrgr9sh及范围见block设计。

## 进程ABI核对

### 私有VM与启动随机输入（2026-11-20）

直接读取[Linux v6.12 mm/mmap.c](https://github.com/torvalds/linux/blob/v6.12/mm/mmap.c)（SHA `590721f62c718c191496173fa34cf1187c39f5043a272afd1065fb7358ab9f7d`）、[mm/mprotect.c](https://github.com/torvalds/linux/blob/v6.12/mm/mprotect.c)（SHA `f4de6380e20eda0d4f516fcc1d8ad6af2aaa52432e0131aabedc264384ada348`），核对私有fd/匿名、offset、FIXED_NOREPLACE、范围/洞/零长度等接口语义；本项目shadow页表/记录/回滚为独立Rust实现，没有复制Linux VM代码。共享/COW/懒分配等未实现不冒称。

[QEMU v10.0.2 hw/riscv/virt.c](https://github.com/qemu/qemu/blob/v10.0.2/hw/riscv/virt.c)（SHA `dfb85521e8186e85d0f7995ed51779a1c9809eee7ef4b644d43d965db6842db1`）实际写32B chosen/rng-seed；[util/guest-random.c](https://github.com/qemu/qemu/blob/v10.0.2/util/guest-random.c)（SHA `4f0598bfe3d49932c7f2ec561f59831d404be7f6220b46055b0287d2ec0b9e50`）非确定性/非replay路径调用qcrypto_random_bytes，固定测试启动无-seed/replay。作为信任平台输入，不等于独立证明宿主熵质量。[RFC8439](https://www.rfc-editor.org/rfc/rfc8439)（原txt SHA `25bef70fbf7a07ff45c2fe4cb7c6ce954eac687413d8610603268b4e4415324c`）2.3block/已知向量用于自写ChaCha20流；没有第三方crate复制/新增依赖，未宣称密码学审计/完整熵池/周期reseed。

匹配原盘checker为官方tag对应commit `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`的basic/user稀疏检出，原源码未改，Windows工作树line ending按实际文件hash记录；与旧8b58dd16…快照分开。仅重判既有串口不改ELF/盘/内核，结果和adapter/source hashes在platform-probe.5eyX04fc/adjudication-302f77a9。每组19接受仍带96/99未知，不能当完整支持或平台成绩。

### PIE/解释器与版本目标补充（2026-11-20）

直接读取[Linux v6.12 fs/binfmt_elf.c](https://github.com/torvalds/linux/blob/v6.12/fs/binfmt_elf.c)，原件SHA `b2607af6ac1522fd28a34902ba8c8bd101a1ce59a2beb4c4aad3ee97753d5bad`，用于load bias、解释器初始entry与AT_ENTRY/BASE/PHDR/NULL语义；只核对接口/布局，未复制实现。内核未宣称提供完整Linux auxv、AT_RANDOM或HWCAP。

原盘提取的真实libc字符串是Ubuntu GLIBC2.35。直接读取该版本[dl-sysdep.c](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/dl-sysdep.c)（SHA `05a4fe62386b1cbe50505f803744c9bf539d2bd6897fa90cdaf292e8829e95e5`）及[dl-osinfo.h](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/dl-osinfo.h)（SHA `49c16516b65b486f83a67286ed33eedf8b382b2e856083d009f99f4bbc307022`）：无VDSO版本note时读取uname.release并作最低Linux版本比较；[riscv/configure.ac](https://github.com/bminor/glibc/blob/glibc-2.35/sysdeps/unix/sysv/linux/riscv/configure.ac)（SHA `4e12806d474e4bb0f07604e4f259529127300299f828761944ff566c380c25ed`）声明LP64基线4.15。核对用于明确ABI目标元数据，不复制LGPL实现、不把Ubuntu补丁包视为完全未改上游。原件仅在忽略logs，实际kernel-too-old及TLS失败日志见elf-runtime.md。

真实解释器来自同一已核验官方原盘的普通文件/glibc/lib/ld-linux-riscv64-lp64d.so.1，137216B；原件/readelf/hash清点run.f0cf6225。目录视图来自显式boot bind策略，源码/ELF/盘未改写；自写PIC链和iovec边界探针不是官方新用例或LTP得分。原失败版本/资源证据分列，未新增依赖或使用新版镜像。

### 2026-11-20 metadata/dirent与原盘来源

直接读取以下Linux v6.12原件，web工具连接失败后以Windows curl取得到忽略logs；仅核对字段/格式与语义，未复制文件系统实现或新增依赖：

| 原件 | SHA256 | 用途 |
| --- | --- | --- |
| [asm-generic/stat.h](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/stat.h) | 8c8b66ab62a09ed42e8793c82edbf4a18ba4362891f1ed91026933e1a6c8cedf | RV64 128B stat字段/有符号值/padding；原UAPI许可证GPL-2.0 WITH Linux-syscall-note |
| [ext4.h](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/ext4.h) | 3a3cdc0439c0c828176bd9f6bc5f25b041f273de29ee0b53c3970716052f114e | inode UID/GID/extra size/epoch/ns与类型相关高size规则 |
| [ext4/inode.c](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/inode.c) | a85d3c8a372212fabef113e9805c0101ec33dc02f7717b2f06bd6bfc40ecc4fa | huge_file特性及inode标志决定i_blocks高位和512B单位 |
| [kdev_t.h](https://github.com/torvalds/linux/blob/v6.12/include/linux/kdev_t.h) | 88c47d8d1979f2c0e11aca3ad52f07d8da574db821a5a2b17bf64c5495991015 | 匿名major0挂载minor的new/huge设备编码 |
| [fs/readdir.c](https://github.com/torvalds/linux/blob/v6.12/fs/readdir.c) | 6985af5159f094beab3d8c9c8ca870fd67907596a415230eb9b09b062bb17b56 | dirent64/8B对齐、count宽度、cookie及复制前缀路径 |

真实inode工具对照为固定镜像e2fsprogs debugfs1.47.0，时间fixture负输入拒绝与修正见设计/调试记录，不是新安装工具。自写metadata probe不冒称官方/LTP程序。

官方预编译资产来自[pre-20250615发布](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615)，API资产id264113517、284247048字节、官方发布SHA `2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087`；tag commit4b40ee92…与当前源夹具8b58dd16…分列，尚未应用checker或宣称源构建完全对应。原资产按其发行来源保留，不写入项目原创代码/许可证或Git；实际NotExecutable反证见platform-image-audit.md。

2026-11-20文件ABI：使用固定ref官方basic的open/read/dup/dup2/getcwd及库的generic syscall编号与原flags，原text.txt SHA `e1b4f9cb4864be469706f8ceb7b4a5e46b579e691da532fa702d35655df11ce8`作为外部测试夹具，保留来源不入内核。内核fd池/RAII/文件事件与自写fd probe为Codex本项目实现，无新第三方依赖或外部FS源码复制；ext4来源沿已有记录。readonly/error及尚未核验完整Linux子语义如实列于design/files.md，未声称符合所有LTP约定。

LTP早期来源盘点：同一固定官方套件ref `8b58dd16d26d30f7c74d48d5832d870d3051b703` 的ltp-full-20240524/VERSION、build-oscomp.sh、include/tst_res_flags.h、exit01/getpid01/getppid01及scripts/ltp/ltp_testcode.sh。只读Git对象，不修改参考检出、安装或引入内核依赖；逐文件GPL原声明归原作者。不是新建LTP上游版本声明，也不是运行结果；来源链接/需求和下一验收见ltp-plan.md。

2026-11-19进程 ABI 核对：直接取得 [Linux v6.12 kernel/exit.c](https://github.com/torvalds/linux/blob/v6.12/kernel/exit.c)，SHA256 `7c28bfc644117470b9cbe6d46c84580de98225755bbb227e61d638ea7104025d`（忽略日志linux-exit-v6.12.c）。核对kernel_wait4的pid_t/options宽度、INT_MIN及do_wait/release_task先于status put_user的错误顺序，纠正先前保留Zombie重试的假设。仅作行为依据，未复制GPL源码或引入依赖。raw clone220/wait4260、SIGCHLD17/WNOHANG1同时对照固定官方basic库及实际进程程序；自写directed probe不冒称官方源，详见design/process.md。

## ext4候选实验（未引入正式依赖）

2026-11-19稀疏边界复审：直接取得[Linux v6.12 extents.c](https://github.com/torvalds/linux/blob/v6.12/fs/ext4/extents.c#L367)，核对ext4_valid_extent与排序验证的32位逻辑末端回卷约束，修正本项目初版u64放宽。原文件SHA ca997b4124cdfd81fe4124187ff00c8c0e325afa4f0b8926b40c17063dc6fd65保留于忽略日志；只核对字段规则，不复制FS实现或引入GPL依赖。合法洞的实际零读取另以e2fsprogs debugfs输出与原文/内核字节对照验证，详见design/ext4-ro.md。

2026-11-19启动策略来源：直接读取固定8b58dd16…的Makefile.sub（basic目录）、scripts/basic/basic_testcode.sh及顶层Makefile（musl/glibc组后缀）；只用于外部boot-plan目录/标签，不复制测例实现进内核。mkdir_.c/test_mkdir/mkdir_test.py和execve.c/test_echo.c的原marker差异按原文件记录在宿主清单；原C与checker均未修改。详见design/boot-plan.md、basic-baseline.md。

2026-11-19 timer接口核对：本地../ax-pci/vendor/sbi-rt 0.0.3/src/time.rs及riscv-0.14.0/src/register/sie.rs，用于TIME/FID/参数/清pending与STIE位号；不复制库实现，不引入依赖。在线规范工具连接失败，观测依据与未测分支见design/watchdog.md，不虚构在线核验。

2026-11-19：config/vendor-hidden/保存这11个包原清单登记的22份隐藏输入的原始字节，按原SHA256命名，原路径可由每包cargo-checksum.json回溯。用途仅为提交过滤后的精确恢复，许可与版权仍随原包，不作为本项目原创；不改包/文件校验值。实际恢复与过滤构建证据见delivery-build.md。

既有rsext4 0.1.0-pre.0/VCS4723849d…/包32c9e89b…仅放忽略的tests-artifacts/fs-candidate作宿主实验，原始包许可声明与缺文本记录见design/ext4-ro.md。Codex直接阅读mount/只读后端/错误输出后拒绝其未修订集成；它的overlay读取与缓存算法没有复制到本内核。后续自有只读格式解析须在代码注明实际格式资料来源，不能写作来源不明的自研完整ext4。

ext4格式常量的可用本地定义：既有../ax-pci/vendor/lwext4_rust/c/lwext4/include/ext4_types.h（外层包0.2.0/VCS0422ace7c91ca6639beec21c67819db8a14a324b），例如EXT4_FINCOM_FILETYPE/EXTENTS/64BIT/FLEX_BG与DIRDATA。Codex实际读该头定义纠正特性语义；只参考格式接口，不复制C文件系统算法、不引入该GPL库。镜像没有完整e2fsprogs结构头时，工具差分只能证明实际变化的位，不能证明未测试位或全部布局。新解析代码具体引用随修正补齐。
