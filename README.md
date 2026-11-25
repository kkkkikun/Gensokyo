# Gensokyo

2026-11-25 提交检查点：LA 原 futex-core 八项退出 0，26 TPASS。双架构共享匿名映射及相关进程、文件和启动机制已整理为 13 个本地功能提交。[提交与验证](docs/stages/2026-11-25-commit-series.md) · [最新交接](docs/handoff.md)

2026-11-25，双架构 pselect6 复用管道就绪，支持 LP64 FD 集、EOF、超时和信号。LA 原 select02/03/04 六项退出 0，68 条 TPASS；原 poll/ppoll 六项通过。[阶段](docs/stages/2026-11-25-pipe-pselect.md)


2026-11-24最新：真实只读 FAT32 挂载和卸载已通过服务器定向回归。LA 原盘缺少第二分区，离线 checker 两组各30/32。另建夹具保持原 ext4 字节并提供实际 FAT32 第二分区，使用原版 basic ELF，两组各32/32。[阶段](docs/stages/2026-11-24-vfat-mount.md)与[交接](docs/handoff.md)。


2026-11-24接手增量（Gemini，未提交）：复审确认 Codex 前序标量及向量定位 IO 后，完成 `SYS_READV=65` 接入（`IovSnapshot` 栈内/有界堆快照、普通/虚拟节点共享游标推进、管道零堆分配阻塞等待与 `pipe.discard(copied)` 前缀保留），新增 `readv-probe` 并发阻塞/前缀/别名反例与 `pipe.rs` 单测；同快照通过 `readv-check`（`run.9bf82a9b`，283 宿主/4× Clippy/相关探针/双构建）、`ltp-readv`（`run.49e15cf1`，4 原 ELF 全部 `exited=0` 且共 30 `TPASS`）、`ltp-positioned-vector`（`run.a2862ecd`，8 ELF 42 `TPASS`）与 `core` `ltp-probe`（`run.79fbbc24`，6 ELF 全通过），`basic` 未重跑仍沿历史 `run.c5e9e64b` 两组各 `30/32`；同时完成 LA64 用户/PCI 主线优先级评估。HEAD 仍 `00cb4ef…`，index 空，未提交/推送；见[readv 阶段](docs/stages/2026-11-24-readv.md)与[实时交接](docs/handoff.md)。


2026-11-24当前未提交阶段：定位向量preadv/pwritev已实现，新增8原始LTP ELF均主体TPASS/exit0（42条）、core6保持，282 host/四Clippy、新向量及旧标量/可写探针与双构建通过。此前标量pread/pwrite阶段保留；basic最新实跑仍沿前轮两组各30/32，mount/umount未补，本轮不重跑，不是官网成绩。HEAD仍00cb4ef…，index空，未提交/推送；[本轮证据](docs/stages/2026-11-24-positioned-vector-io.md)、[交接](docs/handoff.md)。下方旧状态按历史run解释。


2026-11-23接手增量（Antigravity，未提交）：承接 Codex `job-control` 阶段后，先通过 `PageError::OutOfMemory`、`Heap::peak_used` 与 `ForkFailures` 遥测实证定位 `musl/getpid01` 的 `fork ENOMEM` 为主/解释器 ELF 缓冲滞留 `2 MiB` 堆引发的 `vm-metadata` 耗尽，随后将 `user_elf`/`disk_elf` 改为按值移交并提前释放主/解释器缓冲，新增 `elf-lifetime` 大型 ELF 并发 fork 反例。同态树通过 `abi-check`/`elf-chain`/`job-check`/`smoke` 全部门禁，首批六项原 LTP（`exit01`/`getpid01`/`getppid01` musl+glibc）全部 `exited=0` 且主体 `TPASS`（未替代官方裁定），原始 `basic` 盘离线 checker 判定保持两组各 `28/32` 无回退。见[ELF 生命周期阶段](docs/stages/2026-11-23-elf-lifetime.md)与[实时交接](docs/handoff.md)。

2026-11-23接手增量（Codex，未提交）：复核Antigravity的FP/ABI源码与证据后，修复blocked SIGPIPE的pending/解除屏蔽语义，增加真实RAM属主/权限与基础fcntl、六参数文件事件。258宿主、双Clippy/构建及owner/ABI/pipe/FD/FP探针通过，原始basic盘两组保持25/6/1。六项LTP中两exit01保持TPASS/exit0，另外四项越过chown/chmod到MAP_SHARED结果区阻塞；无正式LTP/官网分数。见[接手与验收](docs/stages/2026-11-23-ownership-fd.md)、[实时交接](docs/handoff.md)。

最新（2026-11-23，未提交）：在 RV64 用户浮点现场之上完成[动态链接与 POSIX 兼容增量](docs/design/abi-compat.md)：`newfstatat` 支持 `AT_EMPTY_PATH=0x1000`、`ioctl(29)` 返回 `-ENOTTY`/`-EBADF`、只读 `/proc/meminfo`（`FramePool` 真实统计、零 per-lookup 分配）、每任务 `SignalState`（`134=rt_sigaction`、`135=rt_sigprocmask`、`fork` 继承与 `SIGPIPE` `-EPIPE`）、`sched_getaffinity(123)`、`clock_gettime(113)`、`prlimit64(261)`、`writable-root` 启动 `/tmp` 与无 `CLONE_VM` `clone` TID 标志事务回滚。`abi-check`（`run.CLVMSN8o`）、`persistent-check`（`run.UAh9cp91`，27 项 Python 回归与跨程序持久化）、`smoke`（`run.rLFWu9JD`，46+2 XFAIL）全部通过；固定原始发布盘 RV `musl`/`glibc` 两组仍各 **25 通过、6 失败、1 用户 fault**（`run.88259493` + `adjudication-0b059318`）；6 项 LTP 再探针中 `/musl/ltp/testcases/bin/exit01` 与 `/glibc/ltp/testcases/bin/exit01` 均已 **`exited=0`**（`exit01 1 TPASS`，`ltp_pass_count=null`），4 个 `getpid01`/`getppid01` 穿过 `/tmp` 与 `clock_gettime` 停在 `chown(...,-1,-38): ENOSYS`（见 [阶段快照](docs/stages/2026-11-23-abi-compat.md)）。

前序（2026-11-22，未提交）：[RISC-V 用户浮点现场](docs/design/fp-context.md)已完成并接入完整 `f0`–`f31` / `fcsr` 初始化、陷入保存/恢复、内核退出清理与 `fork` 继承隔离（内核 S 态保持软浮点 `FS=Off`）。254 项宿主测试、双架构 Clippy、`fp-probe`/`process`/`resume`/`pipe`/`probe-user` 与 46+2 `smoke` 回归全部通过；固定原始发布盘 RV `musl`/`glibc` 两组仍各 **25 通过、6 失败、1 用户 fault**（原 checker 接受）。首批 6 个原始 LTP ELF 已全部越过原 `cause=2` 启动浮点故障，`musl exit01` 输出 `TPASS` 并因 syscall `135`（当时误记为 `rt_sigaction`，实为 `rt_sigprocmask`）`TWARN` 以 `Exited(4)` 退出，`musl getpid01/getppid01` 阻塞于 `/proc/meminfo` `ENOENT`，`glibc` 3 项推进到 `libc.so.6: cannot stat shared object: Invalid argument`；尚无平台级 LTP 通过数，详细记录见 [阶段快照](docs/stages/2026-11-22-fp-context.md) 与 [pipes 前置记录](docs/stages/2026-11-22-pipes.md)。LA 用户/PCI 与 `exec` 等仍未完成，无本轮官网分数或 Git 发布。

最新（2026-11-22，未提交）：默认比赛配置已使用[跨程序增量RAM命名空间](docs/design/root-namespace.md)，原盘保持只读。固定官方原始盘的RV musl/glibc两组各 **24通过、7失败、1用户fault**，匹配原checker，比上一版本各增加5项；源夹具同为24/32。249宿主、默认双Clippy/构建、跨组持有和FD/metadata/VM回归通过，最终namespace堆完整回收。没有新增官网分数，LA用户/LTP仍未运行；[快照与限制](docs/stages/2026-11-22-root-namespace.md)保留全部失败。

上一轮（2026-11-22，未提交）：[可写用户文件链](docs/design/writable-files.md)通过真实RV程序，开发feature `contest,writable-tmp` 每程序族持有/tmp，当时默认仍只读、基础源夹具19/12/1；该阶段历史由上方最新命名空间阶段推进，不冒充新增官网分数。

开发进展（2026-11-22，未提交）：首轮[官网日志审查](docs/stages/2026-11-22-first-platform.md)确认1GiB/smp1、RV两组已执行、LA用户路径0。ArceOS组件原包保留，现已完成[有界RAMFS与统一VFS节点](docs/design/bounded-ramfs.md)：246默认/248组件宿主、双架构真实配额/挂载/open-unlink/堆失败回收探针通过，相关旧回归保持19/12/1。尚未接用户可写syscall，不能记新增官方通过；[快照证据](docs/stages/2026-11-22-bounded-vfs.md)与[移植计划](docs/porting-plan.md)说明边界。

2026-11-22发布进展：用户已明确授权本轮候选逻辑拆分commit/push及试测，身份/远程仅本项目设置；具体提交和官网结果分列见[发布记录](docs/stages/2026-11-22-publication.md)。此前“未获授权/未提交”仅对应当时阶段，不能覆盖后续实际状态。

按去年技术规则的初步有限功能候选已准备就绪：最终run.ab4c57bf验证过滤独立源码/空缓存离线双构建、独立产物官方原盘及同产物RV/LA启动关机。见[逐项验收](docs/submission-readiness.md)与[提交范围和正文草案](docs/candidate-commit.md)。没有Git或平台提交；完整比赛能力/材料/有效成绩仍未完成。

2026-11-22最新：线程登记/退出清理已完成。固定pre-20250615原盘（run.33d22ddc）66程序均实际运行，两组各19通过/12失败/1fault；匹配tag原checker接受的19项现unknown0、exit0且资源平衡，不是平台得分。234宿主/双Clippy/用户与线程/进程/恢复/VM回归、源夹具19/32保持；过滤隐藏文件/空缓存离线双ELF构建run.765dfce0通过。LA官方0、LTP未执行；默认协议run.9ed8e4b2也通过（两组/空盘/无盘/双启动）；公开候选文件清单已审阅，尚未暂存或获准提交。见[线程阶段](docs/stages/2026-11-22-thread-exit.md)。

用于操作系统比赛与学习的 Rust 内核。默认 make all 生成 RISC-V 与 LoongArch 内核；RV可从固定比赛ext4盘串行运行有限的真实Linux ABI程序，LA目前限内核构建与启动。

当前支持单核启动、内存发现、物理页分配/回收、分页、固定堆和异常诊断。RV 支持用户态完整 `f0`–`f31`/`fcsr` 浮点现场（按 `sstatus.FS` 隔离，S 态保持 `FS=Off`）、静态 ELF/PIE 与真实解释器（`AT_EMPTY_PATH`/`ioctl`）及有限 `auxv`、独立地址空间 `fork`/`clone`（含 `PARENT_SETTID`/`CHILD_CLEARTID`/`CHILD_SETTID`）、协作调度、`exit`/`wait`、真实身份、`uname`、有界 `brk`、`clock_gettime`/`gettimeofday`/`nanosleep`、`prlimit64`/`sched_getaffinity`、每任务 `SignalState`（`134`/`135`/`SIGPIPE`）、及 FD/pipe、原盘只读文件、只读 `/proc/meminfo`、跨程序新增 RAM 文件与目录（含 `writable-root` `/tmp`）、真实 `stat`/目录、私有匿名/文件 `mmap`、`munmap`/`mprotect` 事务和受信启动熵派生的 `AT_RANDOM`。原始发布盘 RV 每组 25/6/1，源夹具最近一次仍为此前 24/7/1 快照，LA 用户 0。尚无共享/COW/按需 VM、原文件复制写入/磁盘写回、`exec`、异步信号投递/完整 procfs、`getgid`/`fchownat`/`fcntl`、完整 `CLONE_VM` 共享线程/`futex`、抢占调度或 LA 用户态/FPU；等待仍占 CPU，ext4 有界且元数据 CRC 未校验。LTP 主体通过与本轮官网分数未验证，总目标继续。

**原盘有限子集已经实跑通过**：未改写的pre-20250615盘66个程序（含辅助）有50 exit0/14失败退出/2fault。匹配release tag的原checker两组各19/32通过，通过项同时满足exit0、unknown0、资源平衡；其余12失败/1fault明确保留。未提交平台，不能据此报告得分。见[原盘证据](docs/platform-image-audit.md)与[候选验收](docs/submission-readiness.md)。

RV/Linux进程人格声明ABI目标4.15，项目身份仍Gensokyo0.1.0；uname.release标明compat目标，version保留实际项目版本。这不是宿主Linux版本或完整Linux4.15支持保证；未实现接口继续明确失败。

定向回归与失败集合复跑见 [测试循环](docs/testing-cycle.md)，当前交付门槛见 [首次提交验收](docs/submission-readiness.md)。2026-11-19已追回并独立复核六例磁盘执行证据；完整smoke未收口。当前32项完整状态及弱checker限制见 [基础基线](docs/basic-baseline.md)，尚无LTP执行能力。

## 在服务器构建

进程机制与取舍见 [独立进程族](docs/design/process.md)，汇编恢复前置见 [拥有型用户现场](docs/design/user-context.md)。包含父子内存/heap隔离、Zombie上限与回收、wait错误顺序、子fault及族超时后的继续验证。WSL命令启动故障期间的可审阅临时服务器通道及凭据处理披露见 [native运输](docs/native-transport.md)。

文件机制见 [共享打开描述](docs/design/files.md)：父子/dup共享偏移、独立open、局部close/cwd、路径类型和FD容量错误经真实磁盘探针验证；只读范围和剩余失败明确保留。日常用fd-check/fd-probe定向循环，fd-baseline仅在机制里程碑刷新32项。

[RV执行预算](docs/design/watchdog.md) 可终止无ecall死循环并在S态轮询合作退出后继续下一项；它不充当调度时间片或通用S态抢占。默认make all已接 [配置组启动](docs/design/boot-plan.md)，RV预编译原盘已有上述验证；LA用户执行仍缺失。

过滤隐藏文件的独立离线交付构建已验证；精确vendor输入恢复、否定实验与复现命令见 [交付构建](docs/delivery-build.md)。默认产物已接配置目录/组协议，构建和自制夹具通过不代表平台预编译盘或得分已验收。

在本地 WSL/Linux 项目目录执行。服务器需要已验证的 SSH 登录、Docker 与 rsync，本地需要 SSH、tar、rsync。

```sh
# 首次配置；如果 config/remote.env 已存在，请直接编辑它。
cp config/remote.env.example config/remote.env
# 填入目标 SSH 别名或 user@host、端口等个人参数。

bash scripts/remote.sh build   # make all，生成两种架构 ELF
bash scripts/remote.sh smoke   # 启动回归 + 双架构真实异常和现场验证
bash scripts/remote.sh check   # rustfmt + 宿主算法测试 + 双架构 Clippy
```

`config/remote.env`、日志和二进制不进入版本控制。远端脚本使用固定摘要的比赛镜像，不自动安装软件或拉取其他镜像。

每次运行上传独立源码快照，放在服务器 `~/Competition/Gensokyo/runs/` 下；共享编译缓存放在 `cache/target/`。每次任务限用 8 CPU、16 GiB 内存，不联网、不使用特权容器。结果取回到本地 `logs/remote/run.XXXXXXXX/`，包含生成的 ELF、`run.txt`、完整构建/检查 `task.log` 和测试日志。`run.txt` 记录基线 commit、工作区是否有未提交修改和实际上传源码归档的 SHA256；归档保留在远端快照中，上传后校验摘要。失败的任务也会尝试取回日志。

快照和缓存会保留，便于复现；当前未实现自动清理。容器以 root 运行，会在快照和缓存中生成 root 拥有的文件，但不会挂载本地原始源码或服务器其他工作目录。

## 在已有工具链的环境中构建

在比赛镜像内，或已安装指定 Rust 裸机目标与 QEMU 的 Linux 环境中：

```sh
make all                         # kernel-rv、kernel-la，ELF 格式
make run ARCH=riscv64             # 编译并单核启动
make run ARCH=loongarch64
make smoke                       # 启动/异常/内存回归 + ELF 检查，恢复正常 release ELF
make run ARCH=loongarch64 FEATURES=trap-illegal  # 查看真实非法指令异常现场
make run ARCH=riscv64 FEATURES=paging-text-write  # 查看真实代码页写保护异常
make run ARCH=loongarch64 FEATURES=heap-oom      # 查看真实全局堆耗尽处理
make run ARCH=riscv64 GDB=1       # 暂停启动，等待容器内 1234 端口的 GDB
```

`make all` 使用离线且锁定依赖的构建，VirtIO的11包可选依赖源码与许可证在vendor。Cargo配置放在非隐藏目录config，不依赖.cargo。默认启动不挂盘；DISK仅为RV可选只读raw后端，仍不是完整比赛磁盘/网络启动配置。GDB的跨服务器端口转发尚未封装。

内核自身使用镜像已有的 `nightly-2025-05-20`，目标保持 `riscv64imac-unknown-none-elf` 和 `loongarch64-unknown-none-softfloat`，S 态保持 FPU 关闭（不生成内核浮点代码）；RV64 仅在用户态与汇编 trap/context 边界开启 `sstatus.FS` 并全量保存/恢复 `f0`–`f31` 与 `fcsr`（LA 用户态与 FPU 仍未实现）。不同内存大小可通过 `MEMORY=512M make run ARCH=loongarch64` 等方式验证。

## 从哪里开始读

1. `kernel/src/arch/riscv64/entry.S`：固件跳转后如何设置栈并进入 Rust。
2. `kernel/linker.ld.in`：代码、只读数据、data、BSS 和启动栈的布局。
3. `kernel/src/main.rs`：清 BSS、检查数据、打印、关机与 panic。
4. `kernel/src/console.rs` 与 `kernel/src/arch/`：格式化输出和平台操作。

异常路径可从 `kernel/src/arch/{riscv64,loongarch64}/trap.S` 读起，对应 `trap.rs` 定义现场与 CSR 解码。RV 用户 ecall 可返回，用户异常结束当次运行并回收资源；内核异常仍致命。LA TLB 重填单独使用 ertn 重试，没有 LA 用户态或调度支持。

## 文档

- [文档资产维护指南与阶段索引](docs/documentation.md)
- [开发路线](docs/roadmap.md)
- [评测环境与镜像摘要](docs/evaluation-environment.md)
- [启动设计与边界](docs/design.md)
- [内存发现与物理页分配](docs/design/memory.md)
- [内核分页、TLB 与权限验证](docs/design/paging.md)
- [帧所有权与最小内核堆](docs/design/heap.md)
- [受限 RV 用户态、陷入与回收](docs/design/user-mode.md)
- [静态 ELF、官方 write 与复现入口](docs/design/elf.md)
- [进程身份](docs/design/task.md)与[当前 syscall 子集](docs/design/syscall.md)
- [用户 brk](docs/design/brk.md)与[时钟](docs/design/time.md)
- [RV块设备与DMA](docs/design/block.md)、[ext4只读层设计与候选取舍](docs/design/ext4-ro.md)
- [32项 basic 接续状态](docs/stages/2026-11-14-basic-continuation.md)
- [验证记录](docs/debug-log.md)
- [AI 使用记录](docs/ai-usage.md)
- [参考来源](docs/references.md)

算法库宿主测试通过 `cargo +nightly-2025-05-20 test --lib --offline --locked` 运行，不访问真实物理地址。正常启动执行基本内存检查，`FEATURES=memory-stress` 耗尽并回收所有可用帧。

堆由 512 个连续物理帧提供 2 MiB 固定 arena，支持 Box/Vec、对齐、空闲块复用与合并；物理句柄 Drop 回收和堆对象释放是两层生命周期，堆后备页当前长期保留。中断仍须关闭，不具备自动扩容或 SMP/IRQ-safe 内存管理。实际验证快照见调试记录。

当前已审查阶段回归：46项原QEMU通过、2项LA NX已知失败（不计通过），83项宿主、格式与双架构默认Clippy通过；另列RV两profile的三轮十一场景/两定向项与nested。证据run.JiE5Jdm8/run.FrCcUk1d同dirty源码快照；LA NX报告路径仍未验证。正在实现的nanosleep尚未记通过。

当前 RAM 恒等映射是过渡布局，RV 用户区暂限于 `[0x1000, 0x40000000)`。首个官方源 write 闭环已跑通，但依赖 initrd 和静态非 PIE/关闭 build-id 的构建适配；不代表原默认产物、比赛 ext4 路径或完整 basic 已兼容。高地址布局、物理访问与 LA 重填栈仍需后续设计。

`bash scripts/remote.sh probe` 做聚焦自测；已有固定官方测试源快照时，`bash scripts/remote.sh final-official` 检查/构建并运行write/getpid/uname，`bash scripts/remote.sh final-smoke` 做完整回归。测试源提取与适配C限制见ELF设计，源码/命令变更后以阶段对应快照为准。日志/测试源码/二进制不入Git，代码尚未提交。
