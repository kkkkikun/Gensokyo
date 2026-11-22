# 2026-11-13 委派阶段：基础测例前置盘点与服务器基线复现

本文件是受指派的一次聚焦盘点 + 基线复现记录，只描述本次亲自执行的动作、观察到的证据，以及到"第一次真实运行官方 basic 用例"之间的依赖链。本阶段不改内核实现、不新增外部资源、不提交版本。

执行与审查归属：MiniMax 运行服务器任务并撰写初稿；Codex 指挥方随后直接阅读本地取回的 `run.txt`、`task.log`、相关脚本、陷入/分页实现和既有调试记录，修订下列结论。Codex 未亲自重新运行这些服务器任务。下文“亲自执行”指执行者 MiniMax。

## 1. 本阶段范围与授权边界

授权内容：阅读项目文档与实现、确认既有未提交成果的归属、盘点本地已有官方测例材料、在固定比赛镜像上复现一次 `check` 与一次 `smoke`、新增一份阶段记录并同步 AI 使用与阶段索引。

未做且明确不做的事：

- 未执行 `git commit` / `git push` / 改写历史；未暂存任何文件；既有未提交的分页/堆改动全部原样保留，未回滚、未重置、未覆盖。
- 未更换镜像或工具链，未安装任何软件，未拉取新镜像，未清理服务器既有快照、日志或缓存。
- 未把官方测例源码复制到服务器或项目内（见第 5 节的新增外部资源项），未在本阶段编译官方测例。
- 未在内核里加入任何面向测例名称、地址或返回值的特判。

## 2. 亲自执行的验证

### 2.1 环境

| 项目 | 值 |
| --- | --- |
| 远端镜像 | `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`（与 `docs/evaluation-environment.md` 一致，由 `scripts/remote.sh` 固定） |
| 容器约束 | `--network=none --cpus=8 --memory=16g --pids-limit=512`，非特权；服务器独立源码快照挂载到 `/work`，共享构建缓存挂载到 `/target`，不挂载本地原始工作区 |
| QEMU | 镜像内 10.0.2；`scripts/run.sh` 固定 `-smp 1` |
| 工具链 | 镜像内 `nightly-2025-05-20`；目标 `riscv64imac-unknown-none-elf`、`loongarch64-unknown-none-softfloat` |
| 传输 | WSL 本地 SSH，`scripts/remote.sh` 每次新建独立源码快照，共享 `cache/target/` |

### 2.2 被测代码版本

- 基线 commit：`7b6965e685ae82610d2d90b811eae867a2f3da74`。
- 工作区状态：dirty。工作区内为既有分页/堆阶段的未提交成果（`kernel/src/{paging.rs,heap.rs,mm/paging.rs,mm/heap.rs,mm/owned.rs}`、两个架构的 `paging.{rs,S}`、`docs/design/{paging,heap}.md`、三个检查脚本，以及既有文档改动）。本阶段未修改其中任何文件。
- 实际上传源码归档 SHA256：`7e22e3de5d91963e7b8e7f7df9d72646734daaf49d6b4fff3d587659442c6582`。`check` 与 `smoke` 两次运行得到同一摘要，可作为"两次执行的是同一份上传字节"的旁证。

### 2.3 `check`（`bash scripts/remote.sh check`）

- 结果：状态 0。远端快照 `/home/kikun/Competition/Gensokyo/runs/run.8aywyNtX`，本地产物 `logs/remote/run.8aywyNtX/`。
- 内容：rustfmt 通过；宿主算法测试 24 项全部通过；两个架构默认特性 Clippy（`-D warnings`）通过。

### 2.4 `smoke`（`bash scripts/remote.sh smoke`）

- 结果：状态 0。远端快照 `/home/kikun/Competition/Gensokyo/runs/run.AL5ryz9Y`，本地产物 `logs/remote/run.AL5ryz9Y/`。
- 末行汇总：`QEMU cases: 46 passed, 2 known failures (XFAIL, not passes)`。
- 覆盖范围与逐条 PASS 归属（合计 114 条 PASS 行，全部来自实际 QEMU 运行或 ELF 检查）：
  - `scripts/check-memory.py` 16 条（RAM/空洞/保留区/元数据与帧计数，覆盖 512M/1G/2G/4G）；
  - `scripts/check-heap.py` 46 条（连续后备区、拥有型帧、对象回收；其中 4 条标注 `real OOM hook`，对应双架构 release/debug 的真实分配失败路径）；
  - `scripts/check-paging.py` 30 条（MMU 生效、别名生命周期、记账，以及四类真实硬件故障的精确核对）；
  - `scripts/check-trap.py` 8 条（非法指令/断点的精确 PC、异常码、32 个 GPR、哨兵、原始 SP）；
  - `scripts/smoke.sh` 场景级 12 条（双架构 boot/panic/bss-failure 反向测试、debug 启动、512M/2G 启动）；
  - `scripts/check-elf.py` 2 条（两个 ELF 的整数 ABI、物理入口与分离的 RX/RW 段）。
- 口径说明：`make smoke` 按**场景**计 48 项（46 通过 + 2 已知失败）；上表的 114 条是各检查脚本的逐项输出，二者口径不同，不可互相替代。
- 已知失败（2 项 XFAIL，不计通过）：`loongarch64/paging-noexec` 的 release 与 debug。证据在 `logs/remote/run.AL5ryz9Y/logs/loongarch64-paging-noexec-{release,debug}.log`：QEMU 在进入 EENTRY 前反复报告 PNX，日志止于 `qemu-system-loongarch64: terminating on signal 15 ... (timeout)`；同目录 `.qemu.log` 恰好 256 KiB，落在既定 trace 上限。内核的 NX 报告路径**仍未验证**，不得表述为已通过。

### 2.5 只读工具链探测

一次临时容器（无网络、无挂载、无特权，仅执行 `--version`/`command -v`）确认固定镜像内已具备官方 basic 构建所需工具：`riscv64-linux-gnu-gcc` 13.3.0、`riscv64-unknown-elf-gcc`、`loongarch64-linux-gnu-gcc` 13.2.0、`cmake` 3.28.3、`make`、`python3`、`qemu-system-riscv64` 10.0.2。即：官方测例可以在本镜像内按官方构建流程编译，无需新增工具链或安装软件。

### 2.6 与既有文档的一致性

- README / evaluation-environment.md 记录的"46 项通过 + 2 项 LA NX 已知失败 + 24 项宿主测试"由本次亲自运行确认，**无需修正**。
- 初稿把旧 `run.ZJkkj790` 的 NX 失败与当前 XFAIL 比较，推断当前判定不稳定；此结论撤回。两次源码摘要不同（旧快照 `fc40c013…`，本次 `7e22e3de…`），既有 `docs/debug-log.md` 已记录旧任务超时后仍运行，以及后来增加有界 trace/退出处理的过程。当前脚本只在指定退出状态及重复 PNX、目标 PC、未进入内核报告等证据同时满足时记 XFAIL。未对旧快照脚本做逐字节比较，不能确定每项差异，更不能由跨版本结果推断当前实现不稳定。LA NX 内核报告路径仍未验证；本次通过也不证明所有未来运行都稳定。
- 初稿把 `run.lQbJjrqj` 的 check 成功与 `run.cHTkWvFC` 的 smoke 编译失败称为“相同摘要却矛盾”；此判断撤回。`make check` 只做宿主测试、格式和默认特性 Clippy；失败日志则在 `features=paging-noexec` 两种 profile 已完成后，构建 OOM 探针时报 `rust_main -> !` 的 E0308。既有调试记录已解释该条件编译错误与修复。不同命令/feature 的结果不同并不矛盾，归档 SHA256 标识上传字节，不承诺任意构建配置均成功。验证必须同时关联摘要、命令、feature/profile、环境和日志。

## 3. 既有未提交成果的归属确认

工作区脏改动属于既有的分页/堆阶段成果，不是本阶段产生的，也不是待清理的残留：

- 已提交历史只有五个 commit（`3d5acfe` 初始化 → `cb707fe` 双架构启动 → `98193c2` 致命异常 → `d10898a` 启动内存与物理页 → `7b6965e` 证据采集与规范）。
- 分页（第四阶段）与帧所有权/堆（第五阶段）**均未提交**，其设计文档 `docs/design/paging.md`、`docs/design/heap.md` 与实现文件同属未跟踪/已修改状态，与 `docs/design.md` 第五阶段的描述一致。
- 因此"当前实际能力"应以脏工作区 + 本次基线运行为准，不能以基线 commit `7b6965e` 冒充被测版本。

## 4. 官方 basic 测例材料盘点（只读，未编译）

### 4.1 版本与位置

| 项目 | 值 |
| --- | --- |
| 仓库 | `oscomp/testsuits-for-oskernel`（GitHub） |
| 本地路径 | `/home/kikun/Competition/core/oscomp-2027/04-往年测例/testsuits-for-oskernel` |
| 本地可用 ref | `origin/pre-2025` = `8b58dd16d26d30f7c74d48d5832d870d3051b703`（"change image to 20250624"），与 `docs/roadmap.md` 记录一致 |
| 本地当前检出分支 | `final-2026`（决赛 CAgent + BuildStorm 测例，**不含** `basic`） |
| `basic` 目录 | 仅存在于 `origin/pre-2025`，共 98 个文件 |
| 许可证 | 仓库根目录未见 LICENSE 文件；`basic/` 为赛事公开测例材料，其授权状态未在本地材料中确认 |

### 4.2 basic 集合的组成

- `basic/user/`：自带极简 libc（`lib/{main.c,stdio.c,string.c,stdlib.c,syscall.c}` 与 `lib/arch/{riscv,loongarch64}/{crt.S,clone.s,user.ld,syscall_arch.h,syscall_ids.h.in}`）。
- `basic/user/src/oscomp/`：31 个被测程序（每个带一个 `*_test.py` 判分脚本）、`test_runner.py` / `test_base.py` / `ssh_run.py`、`run-all.sh`、`text.txt`。
- `scripts/basic/basic_testcode.sh`：整组包裹标记 `#### OS COMP TEST GROUP START basic ####` / `#### OS COMP TEST GROUP END basic ####`，内部执行 `./basic/run-all.sh`。
- `run-all.sh` 顺序执行的 31 个用例：`brk chdir clone close dup2 dup execve exit fork fstat getcwd getdents getpid getppid gettimeofday mkdir_ mmap mount munmap openat open pipe read sleep times umount uname unlink wait waitpid write yield`。

### 4.3 构建方式与产物形态

- 官方入口：`Makefile.sub` 的 `basic` 目标 → `basic/user/Makefile` → CMake（`ARCH=riscv64`、`CHAPTER=7`）。
- 编译器与选项：`riscv64-linux-gnu-gcc`，`-march=rv64imafdc -mabi=lp64d -mcmodel=medany -fno-builtin -nostdinc -fno-stack-protector`，链接 `-nostdlib -T lib/arch/riscv/user.ld -Ttext 0x1000`。
- 产物：静态 ELF64（自带 libc，无动态解释器需求），文本起始 `0x1000`；`basic/user/src/oscomp/build-single-testcase.sh` 另提供 `riscv64-unknown-elf-gcc -march=rv64imac -mabi=lp64` 的单例构建路径，镜像内两种编译器都具备。
- 判分方式：官方 `test_runner.py` 解析**串口输出**，每个用例按 `include/stdio.h` 的 `TEST_START`/`TEST_END` 输出 `========== START <name> ==========` 与 `========== END <name> ==========`，再由对应 `*_test.py` 判定。这意味着内核串口必须就是用户程序的 stdout（fd 1），比赛输出标记只包裹真实执行结果。

### 4.4 与内核相关的 ABI 事实

- RISC-V：`ecall`，`a7` = 系统调用号，`a0..a5` = 参数，返回值 `a0`。系统调用号取 musl riscv64 通用号（`write=64`、`exit=93`、`exit_group=94`、`getpid=172`、`brk=214`、`clone=220`、`execve=221`、`mmap=222`、`wait4=260`、`openat=56`、`read=63`、`close=57`、`sched_yield=124`、`gettimeofday=169`、`uname=160` 等）。
- 用户库 `fork()` 实际是 `clone(SIGCHLD, 0)`，与 Linux RISC-V 的 `clone(flags, stack, ptid, ctid, tls)` 参数序兼容。
- 入口约定：`_start` 执行 `mv a0, sp` 后跳 `__start_main`，`__start_main` 把 `p[0]` 当 argc、`p+1` 当 argv → 内核必须构造合法的初始用户栈（`sp[0]=argc`、`argv[]`、NULL 结尾），不能只给一段空栈。
- LoongArch：`syscall 0`，`a7` = 号，`a0..a6` = 参数；`_start` 用 `bstrins.d` 把 sp 对齐到 16 字节后同样以 `a0=sp` 传参。
- 浮点：官方默认 RV 构建参数使用 **LP64D 硬浮点 ABI**，内核自身保持整数目标；实际 ELF 标志和指令尚待产物核对。用户代码执行浮点指令需要正确配置 `sstatus.FS`，但单凭硬浮点 ABI 标签不能证明每个程序实际执行了浮点指令，也不能代替寄存器初始化与上下文管理。LA 使用自身的权限和 CSR 约定，不能套用 RV 的 `sstatus`。

### 4.5 最小候选用例（按所需系统调用从少到多）

| 顺序 | 官方用例 | 需要的系统调用 | 额外前提 |
| --- | --- | --- | --- |
| 1 | `write` | `write`、`exit` | 无进程模型需求 |
| 2 | `getpid` | + `getpid` | 单进程 |
| 3 | `brk` | + `brk` | 堆语义 |
| 4 | `exit` / `yield` | + `clone`、`wait4`、`sched_yield` | 进程模型与调度 |

说明：以上都是官方 basic 集合中的**真实**用例程序，不是自写测试。但在达成"内核能加载并执行由官方源码构建的 ELF"之前，任何本地编译的最小程序只能算项目自测，**不得称为官方测例**。

## 5. 到"第一次真实官方 basic 执行"的短依赖链

| 步 | 目标 | 现状与具体锚点 | 验收要点 |
| --- | --- | --- | --- |
| D1 | 用户地址空间 | `kernel/src/mm/paging.rs` 已有 `Permissions.user` 位（Sv39 的 U 位、LA 的 PLV），`validate()` 已禁止 device+user，可直接复用；缺的是用户区映射与独立 root | 能在低虚拟地址区建立 U=1 映射并用 `translate()` 核对权限 |
| D2 | U 态陷入与返回 | `kernel/src/arch/riscv64/trap.S` 目前在**当前栈**上分配现场，`riscv64_trap_handler` 只报告并关机；`scause=8` 已解码为 `user-ecall` 但无 `sret` 路径；`entry.S` 把 `sstatus.FS` 清零 | trap 入口识别 `SPP=U` 并切到内核栈；系统调用分发；`sret` 返回且 `sepc+4`、`SPP=U`、`FS=Initial` |
| D3 | 最小系统调用 | `kernel/src/trap.rs` 目前只有致命报告路径 | `write` 输出到串口、`exit` 结束进程并打印真实退出码；未实现调用返回 `-ENOSYS`，不伪造成功 |
| D4 | ELF 装载与初始用户栈 | `kernel/src/boot/fdt.rs` 已从 DTB 解析 `linux,initrd-start/end` 到 `BootInfo.initrd` 并保留该区间；`scripts/run.sh` 已支持 `-initrd`；缺的是 ELF 解析与装载 | 加载静态 ELF64（入口 `0x1000`），`p_memsz` 尾部清零，构造 argc/argv 初始栈 |
| D5 | 官方用例构建与投送 | 固定镜像已具备官方构建工具链（第 2.5 节）；缺的是把官方 `basic/user` 源码放进构建快照并用官方 CMake 构建，再把产物交给内核 | 见第 6 节的新增外部资源项 |
| D6 | 官方判分 | 官方 `test_runner.py` + 各 `*_test.py` 依赖串口输出格式 | 判分脚本给出真实通过/失败，未运行项不记成功 |

### 5.1 高地址内核迁移在本依赖链中的位置

`docs/design/heap.md` 计划"先迁移高地址内核布局、物理访问与 LA 重填栈，再引入用户空间"。就本阶段目标（第一次真实官方 basic 执行）而言，**该顺序不是硬前置**，理由与代价如下：

- 官方 basic 用例链接在 `0x1000`，而 QEMU RV virt 的 RAM 从 `0x80000000` 起，当前恒等映射只覆盖 `0x80000000..` 区间，`0x1000` 尚未被映射 → 用户程序可以在低虚拟地址区用新分配帧建立 U=1 映射，**不必**先迁移内核。
- 不迁移的代价：内核镜像仍位于低半区（`0x80200000`，U=0），占用潜在用户地址范围。首个实验应显式限制用户区，例如 `[0x1000, 0x40000000)`，并在映射及用户内存访问接口统一拒绝范围外请求；不能只因当前 ELF 恰好较低就认为所有地址都安全。每个用户页表必须保留受保护的内核映射。高地址迁移有利于统一长期布局，但不是 ISA/Linux ABI 对 fork 或 ext4 的硬性前置要求，也不意味着必须逐进程复制整套内核页表。
- 迁移本身的代价与风险较大：链接脚本虚拟基址与物理装载基址分离、启动跳转到高地址、`kernel/src/paging.rs` 的恒等映射改为高地址内核映射 + 物理直映射窗口、`kernel/src/heap.rs` 的堆后备区改到直映射（现有堆指针不可直接沿用）、`scripts/check-heap.py` 与 `scripts/check-paging.py` 中对恒等地址的断言要同步修改、LA 的 `paging.S` 重填路径必须换成物理保存区。现有 46 项绿色回归大部分直接断言恒等布局，回归风险集中。
- 指挥方决定：先实现并验证受限用户地址范围、独立且可回收的用户映射与 RV 陷入返回/`write`/`exit`，以项目自写探针验证边界；验收后再接 ELF、官方 `write` 等小子集。地址范围和物理访问应集中为接口，不能向各模块散布临时常量或把永久泄漏内核根页表直接当成可销毁的进程地址空间。高地址迁移保留为后续布局阶段，其顺序将在用户态验证后重新评估；当前尚未实现上述能力。

## 6. 测试材料与投送路径（尚未执行）

1. **官方测例源码进入项目构建快照**：`basic/user`（源码与官方 CMake 构建）与 `scripts/basic/basic_testcode.sh`、`basic/user/src/oscomp/*_test.py`、`test_runner.py`、`run-all.sh`（判分用）。目前只存在于本机 WSL 的往年测例目录，未进入 `Gensokyo` 项目，也未上传服务器。
2. **官方构建产物如何投送内核**：两种可选路径 ——（a）以 initrd 形式交给内核（`scripts/run.sh` 已支持 `-initrd`，改动最小，但与比赛的 ext4 磁盘 + `execve` 路径不同，必须在记录中写明差异）；（b）先实现 VirtIO 块设备 + ext4 + `execve`（与比赛路径一致，但工作量显著更大）。
3. 指挥方选择先验证用户态，再使用 initrd 投送官方 ELF，避免把磁盘/文件系统同时加入首个执行闭环。已有官方测例的服务器构建属于已授权目标内的测试工作，无需仅因使用已有测试材料再次请求一般授权。考虑授权信息未明确，不将第三方源码直接纳入本项目 Git 历史；后续构建使用固定 ref 的外部测试快照并保存摘要与来源，具体产物和构建方式在执行前核对。这里的 initrd 结果不等同于比赛 ext4 启动路径通过。

## 7. 已知限制

- 本阶段没有运行任何比赛测例，没有产生任何测例通过率；"46 项 QEMU 通过"是内核自检回归，与比赛测例无关。
- 官方 basic 用例尚未编译，产物形态（入口、段布局、是否含重定位/解释器）目前依据官方构建脚本与源码**推断**，未用实际产物核对。
- LA 侧本阶段只在构建与回归层面保持可用，没有用户态；LA 的官方 basic 变体使用 `loongarch64-linux-gnu-gcc` 与 `syscall 0` 入口约定，差异已记录但未验证。
- LA NX 内核报告路径未验证；初稿对当前 XFAIL 不稳定的推断已在第 2.6 节撤回，没有据此修改脚本。
- 官方测例的授权状态未确认；引入前应在 `docs/references.md` 记录来源、版本与用途。

## 8. 下一最小可验证阶段与验收条件（建议）

**阶段名：RV 用户态最小闭环（单进程，U 态 + write/exit + 官方 basic 最小子集）**

范围：只做 RISC-V；不迁移高地址内核；不实现 fork/调度/ext4；LoongArch 只保持构建与回归。

必须满足的验收条件：

1. 内核能从 initrd 装载一个**由官方 `basic/user` 源码经官方 CMake 构建**的静态 ELF64，并进入 U 态执行；内核打印真实入口地址与真实退出码。
2. 官方 `write`、`getpid`、`brk` 三个用例在 RISC-V 上**真实执行**，其串口输出经官方 `test_runner.py` 与对应 `*_test.py` 判分为通过；逐项记录通过/失败/未运行，不做名称特判。
3. 未实现的系统调用返回 `-ENOSYS`，不得以固定成功值冒充；用户程序非法地址访问产生用户页故障，而不是内核 panic 或静默成功。
4. 现有 46 项 QEMU 回归与 24 项宿主测试仍然通过；LA 两项 XFAIL 维持"已知失败、不计通过"，不得记作通过。
5. 记录新的源码快照摘要、dirty 状态、镜像与命令配置、日志路径、逐项结果与首个失败根因；同步 `docs/design/`、`docs/debug-log.md`、`docs/ai-usage.md` 与阶段索引。
6. 明确记录与比赛路径的差异（initrd 投送代替 ext4 磁盘、单进程代替 fork/execve），不将本次结果表述为"basic 套件通过"。

**后续布局工作**：高地址内核布局、统一物理访问接口与 LA 重填栈契约仍需独立设计/验证，不把它们称为 ISA 或 Linux ABI 对 fork/ext4 的硬性前置。本节原先建议一次完成三项官方用例；实际委派进一步拆成“受限用户态机制自测”和“ELF/官方测例接入”，阶段验收分别记录。
