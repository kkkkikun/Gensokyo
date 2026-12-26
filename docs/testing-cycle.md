# 分层构建、测试与修复循环

## 当前五层质量门禁与确定性性能回归体系（2026-12-26，Phase 39）

经过 39 个阶段的持续演进，本项目已形成完整的五层自动化验证闭环（详见 [操作系统设计与分析文档](final-design-report.md) 第九章）：

1. **L1 静态格式与编译门禁**：`cargo +nightly-2025-05-20 fmt --all --check` + 6 组双架构 `clippy -- -D warnings`（`riscv64imac` / `loongarch64-softfloat` × `default` / `contest` / `disk-suite` 全 0 告警）。
2. **L2 宿主算法单测**：`cargo test --lib --config config/cargo.toml --offline --locked`（**400 / 400 PASS**，覆盖页表、帧池、堆、两级惰性虚存、硬件 `W=0` 快照与双架构指令解码/BMH、COW、文件系统、调度与信号）。
3. **L3 宿主脚本与评分解析回归**：`python3 -m unittest discover -s tests/regression -v`（**36 / 36 PASS**）。
4. **L4 独立用户态安全探针与启动自检**：`make smoke` + 全部 **27 / 27** 双架构安全/FP/FCC/异常/分页探针（含 `abi-probe` 根堆峰值严格 `< 1,400,000 B`［实测 `1,395,216 B`］与双架构 `pipe-probe` 64 调用公平性）+ 洁净 `make all` 二进制 SHA-256 逐字节核验。
5. **L5 官方镜像 `-icount shift=1` 性能 A/B 与 24 组双架构只读原盘严格验收**：`scripts/perf-ab.sh` + `scripts/perf-score.py` 执行 6 套件全指标确定性 A/B 回归拦截；`scripts/check-default-entry.py` 在只读未修改官方原盘上验收 **RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**（0 PANIC/TRAP、`heap`/`frames balanced=true`、只读双盘哈希不变、`libctest-musl = 217/217 × 2`、LTP 四列 **`20,487 / 0 / 0`**）。

> 以下保留 2026-11-19 至 2026-11-26 早期测试循环建立与各阶段增量验证历史记录，供过程溯源。

---

2026-11-26 [冻结矩阵与比赛入口](stages/2026-11-26-dual-candidate.md)。固定源码先验两张原盘 basic 与代表 LTP 子集，入口集成后同一归档按两张完整原盘串行验证选中的八个 LTP ELF/每 libc。测试入口、输出协议和快照分别记录。

2026-11-26 `wait-rusage-check` 增加双架构 clone3 ABI 与私有子进程探针。原 LA `ltp-la-clone3-base run.RDUEbjw6` 固定八个 ELF，每项 15 s，含 libc 回退对照。[验证](stages/2026-11-26-clone3.md)

2026-11-26 `wait-rusage-check` 增加双架构 getrusage 裸 ABI 正反例。原 LA `ltp-la-getrusage run.RDUEbjw6` 固定 10 个 ELF，每项 15 s，含两个 wait4 对照。[验证](stages/2026-11-26-getrusage.md)

2026-11-25 `fd-check` 补入 statfs 的 RAM 配额差异、只读 ext4 几何及结构边界。原 LA `ltp-la-fs-stat run.RDUEbjw6` 固定八个 ELF，每项 15 s。[验证](stages/2026-11-25-statfs.md)

2026-11-25，`fd-check` 的双架构定向探针增测 RAM 文件同步及拒绝路径。原盘 `ltp-la-file-sync run.RDUEbjw6` 固定八个 ELF，每项 15 s。[验收记录](stages/2026-11-25-file-sync.md)

2026-11-25，`fd-check` 双架构探针检查两种 `fallocate` 模式。原 LA `ltp-la-fallocate-base run.RDUEbjw6` 固定四个程序和两套 libc，每项 15 s。变更涉及规范页时同步运行 `shared-probe`。[证据](stages/2026-11-25-fallocate.md)

2026-11-25，`fd-check` 双架构探针补入路径截断边界，`ltp-la-truncate-base run.RDUEbjw6` 运行原盘两套 libc 的路径与 FD 截断，共八个 ELF，每项 15 s。[阶段](stages/2026-11-25-path-truncate.md)

2026-11-25 `positioned-vector-check` 增加 LA64 原生偏移 v1/v2 探针。原 LA `ltp-la-offset-vector run.RDUEbjw6` 固定七个程序与两套 libc，每项 15 s，含 seek、旧版和 v2 对照。[验证记录](stages/2026-11-25-vector-v2.md)

2026-11-25，`fd-check` 复用同一个 C 探针在 RV64/LA64 串行运行，覆盖 fork/dup 游标、容量、目标替换、最后写端 EOF 和 CLOEXEC。原盘固定小批 `ltp-la-fd-dup run.RDUEbjw6` 每项 15 s。[阶段结果](stages/2026-11-25-fd-dup.md)

2026-11-24 `readv` 入口：`readv-check` 为 `make check`（`fmt`/283 宿主/默认 RV+LA Clippy）、`contest` RV+LA Clippy `-D warnings` 与 `readv-probe`/`pipe-probe`/`positioned-vector-probe`/`fd-probe` 探针及 `make all`；`ltp-readv` 固定 `readv01`/`readv02`×两 libc，与 `ltp-positioned-vector`、`ltp-probe` (`core`) 串行回归且均不重跑全量 LTP 或无关全 `basic`。详见[readv 阶段](stages/2026-11-24-readv.md)。


2026-11-24定位IO入口：positioned-probe只运行自有位置/offset/错误/append/fork反例并恢复双产物；positioned-check为282 host/四Clippy及positioned/writable/shared/FD/pipe相关阶段门。ltp-positioned固定pread01/02、pwrite01/02×两libc，从同一原盘提取未改ELF；先baseline再实现后重跑，再core与里程碑原盘，不跑完整LTP。[阶段记录](stages/2026-11-24-positioned-io.md)。


2026-11-24 times入口：`times-probe`只构建/执行有界CPU/等待/exec反例并恢复双产物；`times-check`阶段门为282 host/默认与contest双架构Clippy、times/exec/job/ABI生命周期/FP；阶段收口再串行原盘+匹配checker与core六原LTP。本轮一次阶段门已过，无新代码修改后不重复无关检查；等待扫描和忙算阈值不是性能基准。


2026-11-23 execve增量入口：`exec-probe`只构建/运行自有exec正反例并恢复默认双产物，供夹具/局部修复闭环；`exec-check`为279 host、默认/contest双架构Clippy及exec/NOFILE/ABI生命周期/job/FP阶段门；`exec-accept`在同一归档串行追加原basic盘与core六原LTP，用于机制收口，不用于每次小改动。后两种不是全LTP。原盘必须再运行匹配原checker，CLI0或打印execve success均不能代替判定。首次真实原盘已发现装载诊断污染用户输出，必须修内核输出边界，不能让适配器过滤后冒充通过。详见[exec阶段](stages/2026-11-23-exec.md)。


2026-11-23 ownership-check：make check/默认与contest双Clippy、真实owner/ABI/pipe/FD/FP、默认双构建；新metadata/signal语义先定向反例，再同六项LTP观察，再在组合阶段收口一次原始basic盘。最新258宿主/原盘两组25项及LTP MAP_SHARED阻塞见stages/2026-11-23-ownership-fd.md。不要每次小改跑完整smoke或全LTP；阶段中间失败保留，且不同run命令以其原run.txt为准。

IPC循环：pipe-probe定向验证字节、PIPE_BUF/向量/错误回滚、阻塞reader/writer、EOF、默认SIGPIPE、配额公平性和全阻塞预算；pipe-check扩至254宿主、默认/contest双Clippy、进程/恢复/线程/FD与双构建。原盘在本轮调度策略收口后再跑，两个basic组各25/32。后续FP/harness修复只先跑固定6个原始LTP ELF的ltp-probe，不全跑；native runner固定资产SHA复用同一原包，保存临时boot-plan与实际probe kernel，恢复默认配置/产物。启动拒绝/用户fault与LTP判定分开，相关契约在WSL27项通过；未借本机脚本检查声称服务器内核又跑了一遍。

跨程序FS循环：persistent-check/root-accept验证跨组程序身份与字节、namespace Drop的完整heap平衡；root-accept再加FD/metadata/VM门。默认heap不再按每程序相等判定，报告先确认唯一且完整的最终namespace audit，再标注heap_scope；缺失/颠倒/不平衡的audit拒绝放宽。23项Linux契约与249宿主、原始盘每组24/32见root-namespace阶段；后续导出日志兼容的增量脚本测试另在WSL通过24契约，未因此重复跑无关内核门。日常先单失败/相关机制，原始盘只在此类里程碑重跑。

可写文件循环：`writable-probe` 只跑显式开发配置的真实RV用户探针并恢复默认产物；`writable-check` 加246宿主/双Clippy、FD/metadata/VM相关回归和默认双构建。文件边界修正先重跑probe，影响cwd/共享描述符时扩大到相关机制。默认basic在阶段收口单跑一次，19/12/1非零如实保留，不每次全量LTP。具体快照见stages/2026-11-22-writable-files.md。

组件移植循环：ramfs-check运行默认/组件宿主、双Clippy、两架构真实操作与heap回收、默认构建（最新246/248，逐快照见bounded-vfs阶段记录）；ramfs-delivery用过滤源码和空target重复组件host/双运行及21项Linux契约，不跑无关全LTP。VFS/FD边界重构的vfs-check包含FD/metadata/VM/解释器及静态basic基线；已知19/12/1会返回非零，须读逐项结果。小范围挂载修正只重跑相关组件门，不重复全套。官网用户导出日志由analyze-submission-log.py单独摘要，源hash/未知字段保留，参照checker不是平台分数。

候选里程碑新增candidate-check：仅在冻结候选时，从过滤隐藏路径的独立源码树和空target离线双构建，再跑未改官方盘及同产物双启动。日常仍使用thread/fd/vm等聚焦入口，不把候选全量门或全LTP变成每次小修复的必经循环。

线程登记循环：thread-core跑234宿主/双默认及contest Clippy、内核owner-death/只读拒写/回收与原user/nested、双构建；thread-check先真实登记/查询/父子握手，再process/resume/VM与源夹具basic。原盘里程碑另跑，checker可重分析已有日志，无需每改全跑LTP。新证据见[线程登记](design/thread-exit.md)。

VM循环：vm-core先227/230宿主及Clippy、原user/nested和新增内核所有权/失败注入；vm-probe实跑匿名/真实文件private、保护/fault/EOF/执行/回收；vm-check再扩大到解释器、进程/恢复、metadata/FD和源夹具basic。原盘仅里程碑重跑，匹配tag的adjudicate-platform-basic.py可读取既有summary/切片重新判定，无需重建/重启QEMU，输出新目录保留原记录。50exit0、19个oracle接受与unknown96/99缺口分别记录，绝不改成全绿；LTP仍未跑。

动态入口循环：elf-chain先做真实PIC解释器/auxv/转main、缺失解释器回滚和writev错误探针；elf-check扩大到227宿主/Clippy、进程预算/恢复、core6、metadata/FD和完整源夹具basic。原盘platform-probe复用已校验资产（AssetRun仅硬链接固定公开数据，不重放原任务），当前66真实进入解释器但TLS/mmap失败，全部保留。无变化的文档不再重复这些内核门；后续mmap日常先定向/边界，再相关组，原盘里程碑与源夹具分开。

元数据循环：metadata-check为220宿主/双默认与contest Clippy→metadata probe→FD probe→完整basic；仅夹具修正时metadata-accept跳过未变化的宿主门，仍跑真实probe/相关回归/基线。最终源夹具19/32与原盘66装载拒绝分开保存。新增原盘观察器保持exited_zero_unjudged和rejected等，不将CLI0或exit0写成passed，版本/摘要/入口见platform-image-audit.md。

2026-11-20文件循环：`bash scripts/remote.sh fd-probe`只跑真实磁盘FD生命周期与默认双构建；`fd-check`加215宿主/双默认及contest Clippy，`fd-baseline`在这些检查后刷新同机完整32项（仍有失败时任务返回1）。同名native入口复用固定环境。最新17/32与不同快照的进程/core/user回归分列见design/files.md；不因一次小文件修复默认跑整LTP。

LTP提前盘点已锁定同一比赛ref中的20240524源码，区分旧/新框架、proc/共享结果和真实libc启动需求；首批候选与判定器验收见 [LTP接入](ltp-plan.md)。这是源审与下一阶段方案，尚未构建/实跑LTP，不能把basic运行器改名当作已支持。

进程机制后续：`bash scripts/remote.sh process-check` 跑212宿主/Clippy、directed process/原64槽恢复及预算、`clone exit fork wait waitpid yield`、core六例、user/nested和默认双构建；`process-probe`仅定向族验证+双构建。WSL不可启动时同名native白名单复用固定服务器（native-transport.md）。完整32项basic-baseline只在本次共同机制里程碑刷新，之后仍按失败簇定向迭代。LTP未接入，不存在完整LTP每改必跑的默认流程。

后续更新：默认配置磁盘入口与32项阶段基线已建立（见design/boot-plan.md、basic-baseline.md）。日常regression仍为initrd适配，增加未知调用审计/原checker独立记录；mkdir_与execve END按固定源元数据适配，18项Python契约。basic-baseline是完整里程碑且存在失败时退出1，不在每次修复默认运行。LTP仍未接入。

2026-11-19。当前已实现RV basic/initrd结构化运行器；尚无LTP或LA用户态执行能力。完整集合用于发现盲区，日常修复使用定向集合，不能让缩小测试范围变成缩小目标。

## 可用入口

在项目WSL目录，沿用私有服务器配置、固定比赛镜像、8CPU/16GiB、smp1、非特权及离线构建：

```sh
# 仅列选择，不连接服务器。
bash scripts/remote.sh regression --group core --list
# 核心六例，或指定用例/机制组。
bash scripts/remote.sh regression --group core
bash scripts/remote.sh regression getppid write
bash scripts/remote.sh regression --group memory
# 当前basic全部32项；会保留尚未实现能力的失败。
bash scripts/remote.sh regression --group all
# 使用真实取回的summary路径，复跑失败/超时/错误/未运行项。
bash scripts/remote.sh regression --failed-from /path/to/summary.json
bash scripts/remote.sh regression --group time --timeout 60
```

清单在 `tests/regression/basic.json`，机制组允许交叉。core只是已有六项，不代表完整内核覆盖。`--failed-from`与显式选择组合时取交集；空集合拒绝执行，运行中summary不能作为重跑输入。失败选择仅决定新批次用例，不继承旧结果或复用旧二进制。

每批一次构建所选官方程序、一次构建user-elf内核；每例独立QEMU启动。单例失败继续后续，构建失败则全部所选项not_run，不用旧ELF冒充新产物。默认单例30秒、每个构建阶段300秒；日志不覆盖，summary原子更新。此开发入口保留feature产物，不强制smoke或默认双架构重建；参赛候选另验make all。

结果在 `logs/regression/<UTC时间>-<随机ID>/`，服务器取回至 `logs/remote/run.*/`。summary记录源输入指纹、清单/内核/测试ELF/checker SHA256、实际命令/超时/耗时；外层run.txt记录源码归档SHA、dirty、镜像和任务退出状态。指纹包含未跟踪源码/vendor，不含私有连接配置；HEAD不代替被测dirty快照。

## 结果与错误路径

通过需要QEMU正常退出、用户START/END各一次且顺序正确、内核退出0/live身份0/帧平衡/正常启动关机，无PANIC/TRAP，且原checker有效非空、名称匹配、断言全通过。退出0或出现成功文字本身不足以通过。

状态分别为passed、failed（断言/完整性）、timeout、crashed（异常/进程非零）、error（运行器/检查器/输入失效）、not_run；skipped预留但不自动使用。超时和中断终止本次专属进程组及子QEMU，保留部分日志，不杀其他进程。超时即使已有成功文字仍记timeout。缺checker、重复/零断言结果不得通过。

构建/运行间检查源码、内核和测试产物，变化使整批失效；中断记录已开始用例与未开始项，重跑不覆盖失败。Cargo缓存可复用，但仍执行构建并记录实际产物；暂不建立跨批次二进制缓存。每例独立启动不证明同次启动的多程序资源回收，后续另加串行同机集合，不能代替正式测试盘入口。

## 回归选择

1. 保存原失败、命令与快照，分类构建/运行器、缺syscall、ABI、断言、异常、超时；超时不直接归因为性能不足。
2. 修复共同机制后运行原失败、相邻错误/边界及对应机制组，再做阶段核心回归。每修好一类问题加入代表性核心用例。
3. 修改页表、用户拷贝、陷入、调度或公共文件接口时扩大范围，包含核心六例和必要异常/回收探针。共享代码保持双架构构建，架构代码分别实跑。
4. 完整smoke/basic/LTP留给关键机制、候选与提交前；文档/选项修复不重复无关内核回归。已知LA NX XFAIL保留，不计通过。

LTP接入需先固定版本，登记稳定ID、命令/参数、机制标签、前置能力和超时，并据该版本结果协议处理PASS/FAIL/BROK/CONF/WARN等状态，不能套basic规则或把缺条件记成功。先小批实跑形成失败簇，再扩核心集合；内核不得识别测试名/期望输出或返回虚假成功。当前没有LTP通过数。

## 实际验证与贡献

用户2026-11-19明确允许Codex直接实现，不依赖MiniMax。本阶段由Codex实现、运行服务器验证并撰写文档；没有改内核，没有暂存/提交。

- WSL和服务器11项运行器契约测试通过：判定、错误计数、重复/缺失标记、帧泄漏、终态选择、实际超时杀子进程、日志防覆盖；不是官方用例结果。
- `run.K1HQ2EjQ`，dirty归档 `c9eb4e013a467b2f8e6c2d259106799d680f621589c3c4325be50a52e9be0459`：core六例全通过。程序构建2.919秒、测试内核1.467秒是本次观测，不作性能结论。
- `run.vvagFocO`：getppid原checker拒绝，随后write仍执行并通过，整批退出1。失败选择实际只列getppid；该功能仍未实现。
- `run.rkoXWd4l`：0.001秒超时参数实际传到服务器，write记timeout、整批退出1；这是运行器验证，不表示write功能退化。
- 初版远端超时选项格式校验不接受整数默认值，未启动任务即退出；已修复并实跑。上述不同快照不冒称同一归档。
- 未运行完整smoke、LA用户态、LTP；不能引用旧46/2为本阶段同快照结果。

提交草案（仅文字）：

```text
test: add focused basic regression batches with structured evidence

Build one test kernel per batch; run selected cases in isolated QEMU
process groups. Record upstream verdicts, failures, timeouts and provenance.
Support mechanism groups and failed-case selection from terminal summaries.
Preserve logs after errors and reject incomplete or invalid evidence.

Validation: 11 harness tests; server core-six pass, mixed failure/pass batch,
failed-case selection and forced timeout. No full smoke, LTP or LA user run.
Initrd development adapter only. Codex implemented, tested and documented;
earlier kernel implementation and validation involved MiniMax.
```


发布前参数回归：native任务smp-probe复用已核对公开资产，在同固定镜像下以QEMU_SMP=2/MEMORY=2G运行原盘。run.e80629b3两组各19通过，原有12失败/1fault不变；不计LTP或LA用户通过。日常默认smp1，参数回归只在环境/候选改变时使用，不每次全跑。

## 2026-11-24 定位向量 IO

定位向量机制使用positioned-vector-check（宿主/四Clippy→自有vector→旧positioned/writable→双构建）、ltp-positioned-vector（四原程序×两libc）和core小批串行；不因新增隔离分支每轮重复全basic/全LTP。若写共享偏移/pipe/ELF机制发生变化再扩对应门，参数与失败记录见[阶段](stages/2026-11-24-positioned-vector-io.md)。

## 2026-11-24 LA FCC复审补正

新la-fcc-probe/check固定任务待服务器验证（自动审批拒绝未启动）；当前本地补充走独立Rust汇编探针、原LA FP只读输入回归、291host及四Clippy。见[阶段](stages/2026-11-24-la64-fcc.md)。不要把本地QEMU9.2.1与服务器10.0.2混合汇总，限制解除后先la-fcc-check，再contest-boot/相关LA门，之后原LA basic基线。

## 2026-11-24 LA64 原盘基线

学校服务器可直接走 WSL `bash scripts/remote.sh`。`la-platform-probe [既有 run ID]` 校验原资产并记录失败、原串口与资源。[原盘阶段](stages/2026-11-24-la64-release-basic.md)给出复现。串行等待任务与取证完结后再改 runner。

## 2026-11-24 ELF 解释器分段读取

WSL `bash scripts/remote.sh interpreter-check` 是解释器变更的定向门，覆盖大文件尾、截断、回收、exec 事务及双架构静态启动。通过后串行 `bash scripts/remote.sh la-platform-probe run.RDUEbjw6` 对同盘复验。当前证据见[阶段](stages/2026-11-24-elf-interpreter-reads.md)。

## 2026-11-24 FAT32 挂载

WSL 固定任务 `vfat-mount-check` 跑 MBR 上的定向读/卸载和双架构启动回归。原盘用 `la-platform-probe`。使用 `la-platform-vfat` 时报告会标为 vfat-fixture，并核对第一分区仍与原 ext4 逐字节一致。两种结果分列。[阶段](stages/2026-11-24-vfat-mount.md)

## 2026-11-24 LA64 LTP 核心三项

LA LTP 使用 `bash scripts/remote.sh ltp-la-core run.RDUEbjw6`，固定 core 六原 ELF。`la-ltp-startup-check` 先做定向高地址/clone 验收，随后串行复跑。夹具元数据、库路径和程序终态分列。[阶段](stages/2026-11-24-la64-ltp-core.md)

## 2026-11-24 LA64 启动页预算

启动页边界纳入 WSL `la-ltp-startup-check`，LA 288页执行并 fork，289页及内核页冲突拒绝。通过后串行 `ltp-la-core run.RDUEbjw6`，用相同六个原始样本验证。[阶段](stages/2026-11-24-la64-startup-pages.md)

## 2026-11-24 LA 单次 ITIMER_REAL

LA 超时走 `ltp-la-core-audit` 可取原拒绝时的有界请求参数。验收使用 `la-itimer-check` 与同批 `ltp-la-core run.RDUEbjw6`，先验证真实短定时和独立 watchdog，串行只复测六原 ELF。[阶段](stages/2026-11-24-la64-itimer.md)

## 2026-11-24 msync

WSL `bash scripts/remote.sh msync-check` 验证双架构范围/共享/回收和原共享探针，之后串行同六个 LA ELF。[阶段](stages/2026-11-24-msync.md)

## 2026-11-24 wait4 资源统计

WSL `wait-rusage-check` 验证实际 CPU/RSS、后代回收、错误与 times/exec，之后串行 `ltp-la-wait4`、`ltp-la-core`。每批保留原程序、夹具指纹和实际失败。[阶段](stages/2026-11-24-wait4-rusage.md)

## 2026-11-25 PID stat

WSL `proc-stat-check` 验证实际 R/S/Z、回收旧 fd 与既有 wait/exec/ABI。后续严格串行同 `ltp-la-wait4` 和 `ltp-la-core`，保持原样本与失败的原始日志。[阶段](stages/2026-11-25-proc-pid-stat.md)

## 2026-11-25 clock_nanosleep

`proc-stat-check` 的同一个双架构探针增加相对/绝对截止、睡眠中同进程族继续调度、SIGKILL 和回收。使用 `ltp-la-wait4`、`ltp-la-core` 串行复验原 ELF，完整审计基线保留在独立快照。[阶段](stages/2026-11-25-clock-sleep.md)

## 2026-11-25 原时钟休眠小批

`ltp-la-clock-sleep run.RDUEbjw6` 跑原 01/02/04 两个 libc 版本。运行器用 profile 中的 15 s 单项预算写入 boot-plan，原 wait4/core 仍为 5 s。用 02 的实际分辨率、逐组结果和未支持调用核对退出状态，保留旧 TCONF、失败与超时。[阶段](stages/2026-11-25-clock-probe-environment.md)

## 2026-11-25 默认终止信号

沿用 `proc-stat-check` 双架构探针同时验证终止休眠、屏蔽/忽略及僵尸状态。随后串行复验固定时钟、wait4、core 三个原 LTP 小批，预算、样本和 boot-plan 沿用上一轮。[阶段](stages/2026-11-25-default-termination-signals.md)

## 2026-11-25 捕获 SIGINT

`proc-stat-check` 验证真实 ABI 帧、返回页防写、FP/掩码恢复、相对 EINTR/余量、绝对余量未改、坏地址和坏帧拒绝。再依次执行原时钟、wait4、core 小批，用旧输入和预算核对真实断言。[阶段](stages/2026-11-25-caught-sigint.md)

`ltp-la-nanosleep run.RDUEbjw6` 跑原 01/02/04 两组 libc，每项 15 s，保留原默认采样参数和运行库，检查实际 TPASS、退出与余量误差。[阶段](stages/2026-11-25-la-nanosleep.md)

## 2026-11-25 零描述符 ppoll

`ltp-la-kill-group run.RDUEbjw6` 跑原 kill03/06/08，检查 syscall 73 是否仍未支持，同时保留组终止和 wait status 断言。双架构定向补真实睡眠、有/无截止、坏地址、临时 mask 和信号唤醒，使用此处的小批入口做定向与历史回归。[阶段](stages/2026-11-25-empty-ppoll.md)

## 2026-11-25 管道 ppoll

连续执行 `proc-stat-check`、`ltp-la-pipe-poll run.RDUEbjw6`、`ltp-la-kill-group run.RDUEbjw6`。原 poll02 的完整默认样本保留，15 s 预算覆盖 8.25 s 请求时长，原组终止维持 5 s。[阶段](stages/2026-11-25-pipe-ppoll.md)

## 2026-11-25 原生 pselect6

`ltp-la-pipe-select run.RDUEbjw6` 跑原 select02/03/04 两套 libc。该组 25 s 覆盖两个 8.25 s 原计时变体，同时保留其旧架构变体 TCONF。用 `proc-stat-check` 双架构查真实 FD 集合，再复跑原 15 s 的 poll/ppoll 小批。[阶段](stages/2026-11-25-pipe-pselect.md)
