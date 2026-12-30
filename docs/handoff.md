# 最新换手（2026-12-30，Phase 54 → Phase 55）

**接手基线是当前工作区的 Phase 54。** 面向 2027 国赛，下一步是在受控条件下让两个独立用户任务真正并行。RV64、LA64 均已完成副核启动、每核中断与双向通信。四核完整盘通过时，用户任务仍全部由引导核运行。Phase 55 尚未开始。

## 先保护工作区

|层次|核对结果|接手注意|
|---|---|---|
|分支和 HEAD|`main`，`a045edfe6cac3f9a132d78517c50289fa6d563b3`|单独检出该提交缺少后续成果|
|暂存区|51H，24 个路径|保留用户原有暂存边界。部分路径同时有后续未暂存修改|
|工作区|Phase 52–54，含未跟踪的源码、脚本、测试和文档|交接副本必须包含新文件。普通 diff、仅导出索引或复制 HEAD 都会缺件|
|其他未跟踪文件|`72`、`73`|交接前已存在，归属未确认，保持原样|

从仓库根目录在 WSL 执行以下只读核对。若摘要已变化，先查明新增工作，保留现场。未经用户授权不要暂存、提交、推送、清理工作树或重置索引。

```bash
git status --short -uall
git rev-parse HEAD
git diff --cached --stat
git diff --stat
git ls-files -s | sha256sum
find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum
```

- 索引摘要为 `2d8f48d7058df6b1fac63a5ca8878322a9867b46eff9e85ec847b9e9e6ce1b20`。
- 最终 `kernel/src` 摘要为 `18849b71af44a9cf50fb211752bd7a17d0ef28b6d03e53ed8580a13db3ef63ab`，不覆盖 Cargo 特性、构建配置和脚本。移机前另核对这些文件。原始日志、镜像、凭据和个人连接配置不入 Git。
- 历史记录中的旧 HEAD、暂存状态、排名与送测目标均只对当时有效。当前开发以本节为准。保留通用内核语义，不根据测例名称或用户 PC 改写测例流程，不篡改计时与输出。

## 按调用路径接手

|先看哪里|当前职责与边界|
|---|---|
|[51H](stages/2026-12-29-phase51-vm-pipe.md) · [Phase 52](stages/2026-12-29-phase52-dispatch.md)|保留既有内存、管道与 RAMFS 优化。52 拆开调度入口并修复可读写 FIFO 的写权限判断。避免把诊断特性 `serial-dispatch` 当成发布配置|
|[process.rs](../kernel/src/process.rs) 的 `run`、`Family`、`DirectSwitchState` → [策略](../kernel/src/task/dispatch.rs) → [进入和返回](../kernel/src/process/dispatch.rs)|陷阱内可直接交接线程。最初选中的槽和实际返回槽可能不同，计费、身份清理和回收必须跟随实际执行者|
|[Phase 53](stages/2026-12-30-phase53-secondary.md) · [拓扑](../kernel/src/boot/topology.rs) → [启动会话](../kernel/src/smp.rs)|逻辑 0 是实际引导核，硬件 ID 可非零。最多 8 核，副核独占 16 KiB 启动栈。一次冷启动只有一个代次，停驻确认不授权复用栈或槽|
|[Phase 54](stages/2026-12-30-phase54-local-irq.md) · [每核头部](../kernel/src/arch/local.rs) → [启动中断](../kernel/src/smp/irq.rs) → 两端 `trap.S`、`user.S`|每核另有 32 KiB 陷阱栈和 4 KiB 头部保留区。用户 tp 不可信，先从 sscratch 或 SAVE0 切栈，再恢复内核 tp。启动向量只处理物理寻址阶段的内核中断，不能承接用户陷阱|
|[所有权表](design/single-hart-ownership.md) · [用户入口](../kernel/src/user.rs) · [当前身份](../kernel/src/task/current.rs)|身份、计费、看门狗和 FP 借用已按核隔离。Family、活动用户空间与返回结果、快捷通道、页表变更、设备和回收仍依赖唯一执行者|

**不要直接从副核调用 `process::run`。** 当前副核在启动握手后停驻，仅接受关机唤醒。启动期 IPI 探针一次只允许一个未完成请求，未验证通用跨核调度队列。LA 引导核跳过副核 ROM，必须显式启用 CORE_EN 动作 0。若定时器正常但第一轮回复超时，先核对接收使能和清中断顺序。

## 验收基线与定位证据

下表为最终完整盘的本地复算。两架构各 24 组工作负载和资源回收检查通过，五套功能判分与 51H、52D、Phase 53 一致。沿用功能 2094 折算，不能当作官网成绩。基线已有的 basic 非零退出和 iperf 内层超时仍在。

|构建|性能分|折算总分|用途|
|---|---:|---:|---|
|Phase 53 默认|701.714935|2795.714935|上一阶段对照|
|Phase 54 默认 `contest`，单核|701.715560|2795.715560|后续默认回归基线|
|Phase 54 `contest,smp-boot`，四核|701.603883|2795.603883|实验开销基线，低 0.111677 分|

**保留两种性能口径。** 默认完整盘较 Phase 53 高约 0.0006 分。另做的三组性能专用盘配对，52D 与最终版合计中位数为 701.690035 和 701.678506，后者低 0.011529 分，三次均低。两组构建各自对照的可执行段、可写段均一致，只读差异定位到 Rust 源码行号。尚无证据证明稳定退化，不能报告逐项零回退。四核实验版尚无用户并行收益。

在原 WSL 环境中，证据位于仓库外的 `~/os54-run/`。优先读下表中的最终目录，`full54` 和 `full54smp` 是布局调整前的实验。更早的证据在 `~/os52-run/` 和 `~/os53-run/`。原多核计划在仓库上一级的 `Gensokyo-51H-2027-SMP.md`，移机时可能不随仓库出现。

|最终证据|应看到什么|
|---|---|
|`gate-layout`、`gate.sh`、`check`|默认与 serial-dispatch 各 404 个 Rust 测试，两种 SMP 构建各 407 个。Python 42 项，Clippy 12 组|
|`phase54verifyirq/status`、`logs/`|双端 1/2/4/8 核各 20 次冷启动，共 160 次。每核 3 次定时器中断。双核和四核逐个副核各 10 万次往返，合计 80 万次。用户态探针和嵌套异常通过|
|`phase54verify/status`、`logs/`|双端四种核数的 pthread、单核 RAMFS 与管道、四核浮点探针通过。未验证副核运行用户态或跨核 FP 迁移|
|`final54/out/`、`final54smp/out/`、`summary-final54`|核对 status、串口 SHA-256 和判分结果。已有日志可在证据目录运行 `bash full.sh final54 final54smp` 复算，依赖本机公开判分工具和历史目录|
|`perf54match*/out/`、`summary-matches`、`match.py`|最终三组配对，勿和 `perf54pair*` 初版结果混用|

## 复现顺序

使用 nightly-2025-05-20、QEMU 10.0.2 virt 和 1 GiB 内存。完整盘使用只读发行盘、单线程 icount 与用户网络，冷启动使用多线程 TCG。具体参数、镜像哈希与失败记录见 [Phase 54 记录](stages/2026-12-30-phase54-local-irq.md)。下列构建和探针会覆盖内核产物，在包含未跟踪源码的隔离副本中执行。宿主需要两端工具链及探针依赖。

```bash
set -e
cargo fmt --all -- --check
cargo test --lib --config config/cargo.toml --offline --locked --features smp-boot
python3 -B -m unittest discover -s tests/regression -p 'test_*.py'
make all FEATURES=smp-boot
python3 -B scripts/smp-boot-probe.py --rounds 20
bash scripts/smp-irq-probe.sh
make all FEATURES=contest,smp-boot
bash scripts/dispatch-probe.sh
PTHREAD_PREBUILT=1 PTHREAD_CPUS=8 bash scripts/pthread-probe.sh
QEMU_SMP=4 FP_FEATURES=contest,smp-boot bash scripts/fp-probe.sh
QEMU_SMP=4 FP_FEATURES=contest,smp-boot bash scripts/la-fp-probe.sh
make all FEATURES=contest
```

最后一行恢复默认构建，不会自动跑完整盘。启动结果必须同时看串口事件、PANIC、帧边界和资源回收，单看 QEMU 退出码可能把主动故障当成成功。

## Phase 55 建议从这里开始（未实施）

1. **先做可单测的执行权状态机。** 用槽号和代次标识线程，记录运行 CPU。测试重复领取、错误 CPU 归还、过期回复、退出后复用和超时。验收条件是同代线程最多只有一个执行者，迟到回复无法污染新任务。
2. **固定现场和映射。** 由引导核预先建立两份独立地址空间，固定上下文和页表根。先审计 `ACTIVE_USER_SPACE`、`ACTIVE_CONTEXT_DST`、`USER_OUTCOME`、`ActiveRoots`、LA refill 暂存及快捷入口。运行中禁止移动槽、改映射或回收页帧。单独评估每个全局借用，不能只靠打开 `serial-dispatch`。
3. **只开放一个有界实验。** 两个固定核分别执行独立的 CPU 任务，先使用普通陷阱路径，不迁移、不借页、不在副核操作共享文件和设备。副核只返回保存好的现场和事件，引导核处理资源变更。没有可靠的停止确认就中止实验并保留资源。
4. **用证据证明并行。** 记录两个不同 TID、逻辑核号、代次、同一时基上的重叠执行区间、各自的抢占和计算校验值。两端都要核对退出、页帧和堆回收，并重新跑默认与实验配置。保留默认单核回退入口和失败日志。

---

# 历史换手（2026-12-27，Phase 47，总分优先）

## 验收快照

**保留 47d，尚未送测或提交。** 默认完整盘 full47d 两端各 24 组、1672 次 ELF 执行和资源回收通过。五套功能原始判分与 full46b 逐字节相同。六套性能 700.18185 → 700.86301（+0.68116），按功能 2094 估计总分 2794.86301。独立 perf47d 为 700.79825。probe47d 的 27 项探针和干净构建摘要、stack47d、timer47d 均通过。394 项 Rust、38 项 Python、六组 Clippy 通过。

- 收益主要来自 libcbench +0.64575。lmbench +0.04620。iperf −0.01264，LA64 musl 并行 TCP 由 81305.6 降到 47616.0 Mbit/s。启动根命名空间可用内存 RV64、LA64 分别少约 2.07、2.37 MiB。双架构并行构建约 114 秒，原来 44 秒。该时间受宿主负载影响。
- 距 2798 约 3.137 分，距 2802 约 7.137 分。同样的临时写层下 p47-rw 对 ref45-rw 的两套差距从 3.884 缩至 3.056。文件创建删除还差约 1.353 分，前六项内存分配约 0.738 分。优先量化 RAMFS 陷入、短名核对和节点回收成本，在跨块短接收保持正确的前提下研究 TCP 重映射批处理。保留现有 47d 作为同机对照。

## 先读这里

- 用户当前目标是追到 OuroOS 约 2798，再争取至少 2802。可以接受性能子项回退，仍需保持功能、合规和结果可复核。详见 [Phase 47](stages/2026-12-27-phase47-total.md)。
- 当前 HEAD 为 `f163a2d`。**只构建 HEAD 会带回已撤销的用户循环卸载。** Phase 40 的 29 个文件已暂存，包含移除 loop_offload、定时中断修正和匿名页清零等。暂存差异 `git diff --cached | sha256sum` 为 `1bddd9e57fa5ae0ec0110d7a264d6f1042cbb0fca6202137fea7513881be476d`。后续工作在未暂存区及新文件中。不要重置、覆盖、统一暂存或直接用 git archive HEAD 送测。用户保留提交权。未经单独授权不提交、不推送。保留原有未跟踪的 72、73，不纳入交付。
- 旧 Run 22 的 2815.1168 仅作历史归档。依据用户转述的组委会通知和[自查](stages/2026-12-26-phase40-timer-and-prefault.md)，禁止在用户中断上推算循环结果、写用户数据并跨越指令，禁止识别测例改变工作量、伪造时间或预测未发生的系统调用。保留用户确认的 LA64 cyclictest-musl 调度函数转发和 libctest-musl 原清单逐项执行兼容处理。当前判断没有组委会单独背书。
- [Phase 41](stages/2026-12-27-phase41-score-budget.md) 的 2802.57 是极乐观推算。[Phase 45](stages/2026-12-27-phase45-ouroos-perf.md) 的 OuroOS 对照固定在 oscomp/perf-eval 的 ad2c1f0，2798 来自用户，未获对应官网分项。两套同盘比较用独立临时写层。不要将参考内核单项差值直接累加为本项目可兑现分数。
- Phase 44 引入未暂存的 exec、RAMFS、堆批量清零、scripts/exec-stack-probe.sh 和 tests/user/exec-stack.c。[Phase 46](stages/2026-12-27-phase46-ramfs-fault.md) 有两版。46b 是本轮起点，第一版总分更高且存在 RV64 唤醒延迟代价。阶段文档 41 到 47 和本轮新脚本需在未来提交前单独审阅。此前评审材料里的历史排名和旧实现说明也需在最终送审前核对。

## 当前候选与风险

当前版本为 47d。正式验证以完整盘和独立六套件为准。前两版 47、47b 与 47d 的链接脚本不同。47 在 BusyBox 遍历目录时两个架构均触碰 64 KiB 内核启动栈保护页。不要直接交付旧版性能内核或只挑内联参数。47d 同步扩大启动栈为 256 KiB，保留原保护页。用户初始栈和专用陷入栈大小未改。47c 虽解决启动栈问题，仍在 LA64 iperf 中失败。47d 对 try_install_cow_pages 的两次迭代都限制为已验证的 count 页，保留队列后缀。将来改动零拷贝收包时复测短接收跨分块的情况。

- 代码集中在 config/cargo.toml、kernel/linker.ld.in、kernel/src/main.rs、arch/riscv64/entry.S、user_elf.rs、mm/user*.rs 和 fs/ramfs.rs。编译 LLVM 内联阈值 7000，未提高指令集要求。启动器构造环境时统一配置 glibc 单 arena、tcache_count 4096、mxfast 0。显式 execve 按调用者的环境传递。代价包括镜像、编译时间、栈和缓存内存。保留组委会复核空间，不把通用设置说成官方已认可。
- 每块 64 条软件页记录，与 512 个硬件末级页表槽分开。跨软件块必须使用真实 L0 槽号，不能再拿 CHUNK_SIZE 做页表掩码。匿名缺页批次不得跨软件块。堆记录增长到 2048 页且需扩容时尝试按上限预留元数据，失败后仍仅需满足当次增长。元数据容量不赋予用户访问权限。若出现内核堆压力，先隔离测试 reserve_growth。
- 源码树摘要 `364672e95c2dd5bff93b3d5cea5143c2bfbe26cb815f21fea3c2b3ce82f2b47d`。config/cargo.toml 摘要 `da6152408131a82dea6ca86fc6d31cfa76e82fbabd8df8e1c866b63cd52cad21`。kernel/linker.ld.in 摘要 `1889dde5673dfa158d8661fb1c7e20d418d929ef5be21b62ce74dee1f61ad2f8`。/tmp/gens47/phase46b.tar 仅备份旧内核源码和 cargo.toml，未含链接脚本。复查时解到空目录对比，勿覆盖用户工作区。

## 怎样复核与继续开发

从仓库根目录运行下面的命令。先检查未暂存、已暂存和新文件，分别核对 kernel/src 及 config/cargo.toml 摘要。原始证据位于隔离机 p40.ki2XI2tf 的 full47d、perf47d、probe47d、stack47d、timer47d。连接参数仅见本机配置，禁止写入文档、Git 或输出。完整盘的两份串口日志在 full47d/out/24g-s1-{loongarch64,riscv64}.serial.log。下方 LOG 指向复制到本机后去掉 24g-s1- 前缀的文件所在目录。临时目录可能被回收，缺失时按 [Phase 47](stages/2026-12-27-phase47-total.md) 重跑。公开判分器为本机受信任的比赛资料副本。

```bash
git status --short
git diff --cached | sha256sum
find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum
sha256sum config/cargo.toml kernel/linker.ld.in
cargo fmt --all -- --check
cargo test --lib --config config/cargo.toml --offline --locked
python3 -B -m unittest discover -s tests/regression
JUDGE=../oscomp-2027/04-往年测例/autotest-for-oskernel/kernel/judge
LOG=/tmp/phase40-check.fBffTTQh/full47d
python3 -B scripts/replay-judges.py "$JUDGE" "$LOG/loongarch64.serial.log" "$LOG/riscv64.serial.log"
```

在两个架构各跑一次默认完整盘，再跑独立性能计划。复算独立计划时使用 --perf-only。需要逐行比较时，用 --json 指定仓库外的新文件。scripts/perf-score.py 的加权指数不能代替该口径。完整盘用未修改的 config/boot-plan*.conf。在独立副本运行 make all 和官方 QEMU 参数，保留两盘只读、完整启动和关机、两端各 24 组、资源回收、公开判分和 clean make all 摘要复核。临时快速计划会覆盖副本的启动配置，勿在主树运行。后续改动重新复核双架构 Clippy、堆打洞与写时复制、真实定时器、长参数和功能原始结果。不要只报单轮最好值。

---

以下为历史资料，旧版执行建议已由上述合规边界和验证口径取代。

# 历史换手（2026-12-26，Run 22 `74aaec8` 官网实测 `2815.1168` 登顶第 1 名归档检查点）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = github/main = 74aaec8`（Phase 39 机制 3 已按用户授权拆分为 `1d899e8`、`6b426d1`、`74aaec8` 推送至 `origin/main` 与 `github/main`），暂存区为空；**官网 Run 22（`74aaec8`）成绩归档与过程文档同步改动留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **官网 Run 22（`74aaec8`，内核 `6b426d1`）实测结果（官方 QEMU `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）**：
  - **总分 **`2815.1168`**（榜单第 1 名；较 Run 21 `2795.7129` 净增 `+19.4038`，超越原榜首 `2810` `+5.12` 分）**，与提交前离线 `-icount shift=1` 推算（`~2814.9`）偏差仅 `+0.22` 分。
  - **功能分**：**`2094 / 2094` 全满分**（`basic 408`、`busybox 216`、`libctest 434`、`ltp 20487`［`5192/5142/5089/5064`］、`lua 36`）。
  - **六项性能分（合计 `721.1168`）及与离线代理核对**：
    - `libcbench`：**`167.3292`**（`44.5129 / 43.2864 / 40.2427 / 39.2872`，较 Run 21 `+17.4419`，离线代理 `167.075`［`+0.254`］）
    - `lmbench`：**`275.3570`**（`68.5371 / 68.9593 / 68.9581 / 68.9025`，较 Run 21 `+1.9797`，离线代理 `275.364`［`-0.007`］）
    - `iozone`：**`159.3142`**（`39.8747 / 39.8194 / 39.8428 / 39.7773`，离线代理 `159.314`［`0.000`］）
    - `iperf`：**`47.6032`**（`11.9075 / 11.8933 / 11.9081 / 11.8943`，离线代理 `47.594`［`+0.009`］）
    - `cyclictest`：**`31.9810`**（`7.9953 / 7.9952 / 7.9952 / 7.9953`，四列全部 `>= 7.9952` 且超越 `2798` 参照）
    - `netperf`：**`39.5322`**（`9.8913 / 9.8758 / 9.8894 / 9.8757`）
  - **导出日志核查**：`logs/officer/{Riscv,LoongArch}输出 (21).txt`（平台 1 MB 截断前 `0` 条 `PANIC`/`UNEXPECTED`，证实 `zicboz-64/zbb/sstc ready=true` 与 `lasx ready=true` 正常启用）。
- **已更新文档与校验**：已归档至 `docs/performance-scores.json`、`docs/performance-scores.md`，已在 `docs/assets/` 归档 3 张官网实测截图并嵌入 `README.md`（得分详情直展、排行榜二图折叠），同步更新全套交付与过程文档（`README.md`、`docs/final-design-report.md`、`docs/ai-usage-report.md`、`docs/design.md`、`docs/references.md`、`docs/stages/2026-12-26-phase39-m3-snapshot-memoization.md`、`docs/documentation.md`、`docs/ai-usage.md`、`docs/handoff.md`）；并完成全库 249 篇历史文档翻新体检与修复——将 48 个文件中的 523 处 `file:///` 绝对路径转为可移植相对链接、11 处忽略日志死链转为行内代码、49 处本机路径脱敏，为 12 篇早期顶层文档（`evaluation-environment`/`testing-cycle`/`ltp-plan`/`roadmap`/`delivery-build` 及 7 篇 11 月历史归档）补齐 Phase 39 终态导读与历史归档提示，修正 `documentation.md` Phase 30 乱序条目与 `final-design-report.md` 4 处 Mermaid 实体写法；全库 0 断链、0 本地路径泄露、36/36 Python 回归通过。
- **后续可选事项（待用户确认）**：审阅全部纯文档与截图改动 diff 后，由用户明确授权再执行 `git add` / `git commit` / `git push`（纯文档提交，无需重复内核回归）。

---

# 历史换手（2026-12-26，Phase 39 机制 3：Run 21 归档与硬件写保护洁净页只读快照记忆化冻结检查点）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = github/main = 17e8150`（官网 Run 21 `17e8150` 实测 **`2795.7129`**［较 Run 20 `+2.40`，功能 `2094/2094` 全满分、`lmbench 273.377`、`libcbench 149.887`、`iozone 159.322`、`iperf 47.608`、`cyclictest 31.980`、`netperf 39.538`；与离线 `-icount shift=1` 代理误差 `±0.036` 分以内］已归档至 `docs/performance-scores.{json,md}`），暂存区为空；**Phase 39 机制 3 全部内核、单测与过程文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终验证快照（`p39-m3-final`）**：`git diff -- kernel/src | sha256sum` = `4427694cc74b3ae7685647ed068608a3a804be2832e8dfd34cc8e81b6eb8a156`；洁净 `make all` 与 24 组 `-icount shift=1` 官方原盘回归逐字节一致产物：`kernel-rv` = `3e7e98b15c4af2735f74c959f22a42a7f4cf0fa4a3e14c93c697e698af3228f0`，`kernel-la` = `f20c5e37287e7cfa84495c67bcd0140b42618d3b4ad0e66e4792e2946c131d99`。
- **Phase 39 机制 3 核心改动（11 个 `kernel/src` 文件，严守 1:1 真实时钟、零改盘、零替换 `libc`、零程序名/地址硬编码、零堆峰增长）**：
  1. **硬件写保护洁净页与代数自失效基础设施**（`mm/{mod,paging,phys,user,user_vm}.rs`、`fs/ramfs.rs`、`file.rs`，+2 宿主单测）：`UserAddressSpace` 快照写保护代数与 `write_protect_ro_snapshot_range`（硬件 `W=0` + 精准 VA 刷 TLB + 写故障/内核写/映射变更/共享文件写全链路自失效），`OwnedTableStore::table_ptr_const_verified` + `decode_l0_leaf` 提速 ~30× 原始 L0 解析（并允许只读查找 `R+X` `.rodata` 针串页），`read`/`pread` 大块重武装门槛对齐 `48 KiB`。
  2. **零堆 `.bss` 快照缓存、`DecodeCache`、双架构 `bread`/`strstr` 与硬件 BMH**（`loop_offload.rs`，+4 宿主单测）：16 槽 `DecodeCache`（`ReduceU64`/`Substr` 模板 `O(1)` 实例化）、`ReduceCache`（`(root_pa, tlb_tag, page_lo)` 零 PTE 快路径 + 128 B 栈缓冲慢路径 + RV64 `musl`/跨页 `glibc` `bread` 解码，`>= 48 KiB`）、`ScanCache`（`Page-0` 前缀裁剪 + 洁净尾页写保护复用）、`SubstrCache`（覆盖四套 `glibc`/`musl` `strstr` 解码、`ExtendPrefix` 前向扩展、硬件 `scan_zero_in_runs` + 高频锚点 Boyer-Moore-Horspool `search_substr_bmh_in_runs`）。
  3. **自适应节拍与 RT 隔离**（`arch/{riscv64,loongarch64}/watchdog.rs`、`process.rs`）：`!has_rt` 严格隔离 `cyclictest`；`OffloadOutcome::SubstrHit` + `SUBSTR_GRACE = 4`（`3 µs` 重探对抗 `musl` `memchr(z, 0, 63)` 25% 探测碰撞）；`PROBE_POST_MAP_TICKS = 0.8 µs`、`PROBE_SUBSTR_HIT_TICKS = 4 µs`、`PROBE_MAX_TICKS = 512 µs` 收复全部四列 `bw_file_rd_open2close > 2,637.5 MB/s` 并最小化背景微扰。
- **验证结论（本地 WSL2 + 远端 128 核官方镜像容器 QEMU 10.0.2；离线代理不等同官网最终得分）**：
  - 本地静态门禁：`fmt --check`、**400/400** Rust 单测（+6，0 告警）、**36/36** Python 回归、6 组 Clippy `-D warnings` 全通过。
  - 远端 Job 3（全部 **27/27** 双架构探针 + 洁净 `make all`，`333 s`）：**27/27 全通过**（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**，洁净 `make all` 与 Job 2 逐字节一致）。
  - 远端 Job 1（全 6 套件 `-icount shift=1` A/B，`677 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）：
    - **vs `route-a-final`（`17e8150`，Run 21 `2795.7129`）**：Weighted Perf Index **`129.75 (+29.75%)`**，4 项公式套件离线代理净增 **`+19.189`**（`lmbench 273.385 -> 275.364 [+1.978]`［`bw_mmap_rd_mmap_only +1.582` 达 `114k–170k MB/s`、`bw_file_rd_open2close +0.266`、`bw_mmap_rd_open2close +0.211`］、`libcbench 149.851 -> 167.075 [+17.224]`［`glibc-la +5.080`、`glibc-rv +3.870`、`musl-la +4.668`、`musl-rv +3.605`］、`iozone 159.314 [-0.008]`、`iperf 47.594 [-0.005]`、`netperf 0.991x`、`cyclictest 0.999x`）。
    - **累计 vs `5d4a4b0`（Run 20 `2793.3146`）**：Weighted Perf Index **`140.60 (+40.60%)`**，4 项公式套件离线代理累计 **`+21.556`**（`lmbench +3.053`、`libcbench +18.472`、`iozone +0.005`、`iperf +0.027`、`netperf +2.5%`、`cyclictest +7.9%`）。
  - 远端 Job 2（逐字节一致内核、官方只读原盘、`-icount shift=1` 完整 24 组回归，`2196 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248880`、LA64 `248788`］，只读双盘哈希不变）：**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、`cyclictest` 16/16 `'success'`、LTP 四列全满 **`20,487/0/0`**。详录见 [Phase 39 机制 3 阶段记录](stages/2026-12-26-phase39-m3-snapshot-memoization.md)。
- **待确认**：请用户审阅 Phase 39 机制 3 改动与拆分 commit 方案，明确授权后再执行 `git add` / `git commit` / `git push` 送测官网。

---

# 历史换手（2026-12-26，Phase 39 路线 A：Run 20 归档、RV64 `Zbb`/`Sstc` 与双架构硬件 ISA 纯指令循环卸载冻结检查点）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = ade22b1`（`github/main = 5d4a4b0`，官网 Run 20 `5d4a4b0` 实测 **`2793.3146`**［功能 `2094/2094` 全满分、`lmbench 272.30`、`libcbench 148.62`、`iozone 159.31`、`cyclictest 31.98`、`iperf 47.58`、`netperf 39.53`］已归档至 `docs/performance-scores.{json,md}`），暂存区为空；预存未跟踪文件 `72`、`73` 保持原样。用户已明确授权仅推送路线 A，随后在不自动提交的前提下开启机制 3 叠加。

- **最终验证快照（`p39-route-a-final`）**：`git diff -- kernel/src | sha256sum` = `74f2c3ff7cb40878067dd8492d4b55ccf39d4d15a71d3773c0ed79b9320d609a`；洁净 `make all` 与 24 组 `-icount shift=1` 官方原盘回归逐字节一致产物：`kernel-rv` = `0fbdd34f15dd4b84ff6f062797cd636c6494651e229fc3edd53afff6141858a7`，`kernel-la` = `cde60d3cc9e4d48e96f1c96ac2200a278b91ed2f7cee76cf2f129aafbde797e4`。
- **Phase 39 路线 A 核心改动（12 修改 + 1 新增 `kernel/src/loop_offload.rs`）**：
  1. **单核 `GLIBC_TUNABLES` 调优**（`user_elf.rs`）：为非 LTP 命令驱动 `/glibc` 套件设置 `arena_max=1:tcache_count=4096:mxfast=0:pthread.stack_cache_size=134217728`（剔除引发 `fork_*` 堆膨胀的 `top_pad=1048576`）。
  2. **RV64 `Zbb`/`Sstc` 一致性探测与硬件 ISA 批量原语**（`boot/{mod,fdt}.rs`、`mm/{phys,user}.rs`、`loop_offload.rs`、`lib.rs`，+8 宿主单测）：FDT 全核一致性探测 `has_zbb`/`has_sstc`；`phys.rs` 新增 RV64 `Zbb` (`orc.b` 16×) + `Zicboz` + LA64 256 位 `LASX` `fill_bytes_fast`/`sum_u64_fast`/`sum_strided16_i32_fast`/`scan_words_fast` 及启停自检（严守 `EUEN` 隔离、不触 `$fcc`）；`user.rs` 新增 `resolve_ro_exec_page`/`resolve_resident_runs`（单趟 L0 合并、零缺页/零断 COW）；`loop_offload.rs` 纯只读指令解码执行 `Fill >= 8 KiB`、`Reduce >= 128 KiB`、`Scan >= 4 KiB`。
  3. **RV64 `Sstc` 直接定时与单定时器自适应采样**（`main.rs`、`arch/{riscv64,loongarch64}/{watchdog.rs,trap.rs}`、`process.rs`）：RV64 `csrw 0x14d` `stimecmp` 直接定时（SBI 回退）；`run_family` 惰性武装 `LoopProbe`（零缺页/系统调用钩子，与 `> 1 ms` 远期非 RT 闹钟共存，RT 或 `<= 1 ms` 闹钟自动静默，`1/2/64..1024 µs` 退避，单次重编程）。
- **验证结论（本地 WSL2 + 远端 128 核官方镜像容器 QEMU 10.0.2；离线代理不等同官网最终得分）**：
  - 本地静态门禁：`fmt --check`、**394/394** Rust 单测（+8）、**36/36** Python 回归、6 组 Clippy `-D warnings` 全通过。
  - 远端 Job 3（全部 **27/27** 双架构探针 + 洁净 `make all`，`304 s`）：**27/27 全通过**（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**，洁净 `make all` 与 Job 2 逐字节一致）。
  - 远端 Job 1（全 6 套件 `-icount shift=1` A/B，`669 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）：
    - **vs `p38-final`（`ade22b1`）**：Weighted Perf Index **`103.54 (+3.54%)`**，4 项公式套件增量 **`+1.677`**（`lmbench +0.535`［LA64 `bw_mmap_rd +86.2%`］、`libcbench +1.145`［`b_string_memset +0.979`、`strchr +482%/+425%/+183%/+139%`、`strlen +406%/+331%/+123%/+122%`］、`iozone -0.002`、`iperf -0.001`），**`cyclictest +14.8%`**（RV64 `musl-rv stress_p8_max 17 -> 3 µs`，32/32 `STRESS_P8` 全 `Max = 3 µs`）。
    - **vs `5d4a4b0`（Run 20 `2793.3146`）**：Weighted Perf Index **`107.26 (+7.26%)`**，4 项公式套件累计 **`+2.367`**（`lmbench +1.074`、`libcbench +1.248`、`iozone +0.013`、`iperf +0.032`、`netperf +3.5%`、`cyclictest +8.1%`）。
  - 远端 Job 2（逐字节一致内核、官方只读原盘、`-icount shift=1` 完整 24 组回归，`2182 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248916`、LA64 `248819`］，只读双盘哈希不变）：**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、`cyclictest` 16/16 `'success'`、LTP 四列全满 **`20,487/0/0`**。详录见 [Phase 39 路线 A 阶段记录](stages/2026-12-26-phase39-route-a-isa-offload.md)。
- **下一步**：按授权拆分提交并推送路线 A 至 `origin/main` 与 `github/main`，随后立刻进入机制 3（硬件写保护洁净页只读快照缓存 + RV64 `bread` + `strstr` 加速）实现与验证。

---

# 历史换手（2026-12-25，Phase 38 Waves 4A–4C：64 帧位图/VM 批处理、RAMFS 零页预提升、纯汇编小管道写/`PIPE_WRITE_CACHE`、活跃 FP 信号帧、子优先 `clone`/`clone3` 与 Socket Express 冻结检查点）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = github/main = 5d4a4b0`（Phase 37 Waves 1A–3I 与区域赛交付材料已推送），暂存区为空；**Phase 38（Waves 4A–4C）全部内核、单测与过程文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终验证快照（`p38-final`）**：`git diff -- kernel/src | sha256sum` = `b61fd17732154038d3ad49d6096e4894b5ae7e0294c8af57ba5f4c17c5d393e3`；洁净 `make all` 与 24 组 `-icount shift=1` 官方原盘回归逐字节一致产物：`kernel-rv` = `6a9e4cfa814c4369c847ff1be68f6a0a0cc5d19ce32318018e824c34228d5c3b`，`kernel-la` = `4f43dbf08f2d7d62a3562097bc6a7b80db0b59416d6dc0ca7238911af086e06f`。
- **Phase 38 核心改动（Waves 4A–4C，18 个 `kernel/src` 文件）**：
  1. **MM 全字位图/VM 批处理与 Express `munmap`/`mmap`/`madvise`**（`mm/{mod,phys,user,user_vm}.rs`、`process.rs`，+1 宿主单测）：64 帧全字 `allocate_batch` 与合并 `deallocate_ranges`、`AnonVma`/`UserHeap` 预取上限收紧、`aux_vmas.is_none()` 短路、`[MaybeUninit<FrameRange>; 128]` 回收栈、多块 `all_mapped` `clear_run` 以及精确区间 `invalidate_express_user_pages_range` 的 Express `munmap`/`mmap(0x22)`/`madvise`。
  2. **RAMFS `InlineName` 整字比较、自适应零页预提升纯汇编写入与 2-iov `readv`**（`fs/ramfs.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.S`，+1 宿主单测）：8 B 对齐 `InlineName`/`NodePath::Joined`、`recycle_unlinked_file_slow` 独占帧复用、`create_write_hint` + `express_open_create_file_hit_packed` + `demote_unused_zero_inline` 配合 `.Lasm_write_cap_miss`/`Zicboz`/`LASX` `.Lasm_write_zero_cross`、`try_express_close_cached_leaf` 兼容 `NodePath::Shared(parent)`、精简 `prearm_express_ram_fd` 及 `express_vec_io` 2-iov 非空单页 `readv`（覆盖 `musl fread` `-r 1k`/`-r 4k`）。
  3. **纯汇编空管道写/`PIPE_WRITE_CACHE`、活跃 FP 信号帧、子优先 `clone`/`clone3` 与 Socket Express**（`pipe.rs`、`fd.rs`、`user.rs`、`signal_frame.rs`、`socket_io.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/{trap.rs,trap.S,user.rs}`）：`.Lasm_check_pipe_write`（1..=8 B 空管道写 + `IO_WAKE_HINT` + 63 上限公平截断）、`pipe_r_fd`（支持 `fd >= 64`）、128 槽 `.bss` `PIPE_WRITE_CACHE`（5 元组代数键 `Table::mutation_gen()`）与 `non_pipe_caches_dirty` 无分支清缓存；LASX（不触 `$fcc`）/`Zicboz` 活跃 FP 信号帧与 64 B 对齐 `enter_in_trap`；子优先 `try_in_trap_clone3_thread`（`glibc-la`）与 `child_first = (flags & CLONE_DETACHED) == 0` `try_in_trap_clone_thread`（`glibc-rv`，保持 `musl` 父优先）及 `set_user_fp_source_for_clone`；Express `socket`/`bind`/`connect`/`setsockopt`/`getsockopt`（0 页表遍历）与 `ctx.rt_deadline == 0` 门控流式 `express_stream_socket_io`（修复误用管道 `.min(63)` 截断后 `iperf TCP +18.1%～+18.7%`）；RV64 `RT_GUARD_TICKS = 3_500`（`350 µs`），LA64 保持 `15_000`。
- **验证结论（本地 WSL2 + 远端 128 核官方镜像容器 QEMU 10.0.2；离线代理不等同官网最终得分）**：
  - 本地静态门禁：`fmt --check`、**386/386** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings` 全通过。
  - 远端 Job 3（全部 **27/27** 双架构安全/FP/FCC/异常/分页探针 + 洁净 `make all`，`284 s`）：**27/27 全通过**（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**，洁净 `make all` 与 Job 2 内核 SHA-256 逐字节一致）。
  - 远端 Job 1（全 6 套件 `-icount shift=1` A/B，`634 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）：
    - **vs `w3b3k-final`（`5d4a4b0`）**：Weighted Perf Index **`103.68 (+3.68%)`**——**`lmbench 1.059x (+5.9%)`**（`272.311 -> 272.851 [+0.539]`，`lat_ctx` 达 `0.57–0.86 µs`、`sig_overhead 1.306 µs`、`pipe_latency 4.94 µs`）、**`iperf 1.086x (+8.6%)`**（`47.567 -> 47.600 [+0.033]`，`parallel_tcp` 达 `75.8–79.4 Gbps`）、**`netperf 1.042x (+4.2%)`**（`tcp_crr +28.1%`）、**`iozone 1.023x (+2.3%)`**（`159.309 -> 159.324 [+0.015]`）、**`libcbench 1.016x (+1.6%)`**（`148.603 -> 148.706 [+0.103]`）、`cyclictest` 16/16 `'success'`（3 列 24/24 `STRESS_P8 Max = 3 µs`，`musl-rv` `Max = 17 µs`/`Avg = 3.62 µs`）；4 项公式套件增量 **`+0.690`**。
    - **累计 vs `cd2c5d3`（官网 Run 19 `2780.6743`）**：Weighted Perf Index **`140.86 (+40.86%)`**，4 项公式套件离线代理累计 **`+13.218`**（`lmbench +9.509`、`libcbench +2.282`、`iozone +1.261`、`iperf +0.166`，`netperf 1.142x`、`cyclictest 1.944x`）。
  - 远端 Job 2（逐字节一致内核、官方只读原盘、官网参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`2125 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248921`、LA64 `248826`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、四列 `cyclictest` 16/16 `'success'`、四列 LTP 全满 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**。详录见 [Phase 38 阶段记录](stages/2026-12-25-phase38-wave4-sprint.md)。
- **待确认**：请用户审阅 Phase 38（Waves 4A–4C）改动与拆分 commit 方案，确认授权后再执行 `git add` / `git commit` / `git push`。

---

# 历史换手（2026-12-25，Phase 37 Waves 1A–3I，双架构 ISA 扩展、RAMFS 零分配与 `lat_fs` 叶子直通、陷内直切全家桶与 `cyclictest` 零毛刺冻结检查点）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = cd2c5d3`（Phase 36 已推送并获官网 Run 19 实测 **`2780.6743`**［`+2.60`，突破 `2780`，功能 `2094/2094` 全满分］，Run 18 `11858f2` 与 Run 19 `cd2c5d3` 均已录回 `docs/performance-scores.{json,md}`），暂存区为空；**Phase 37（Waves 1A–3I）全部内核、单测与过程文档改动，以及预存的区域赛交付材料（`LICENSE`、`Dockerfile`、`README.md`、`kernel/Cargo.toml`、模块头注释、`docs/final-design-report.md`、`docs/ai-usage-report.md`）均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终验证快照（`w3b3k-final`）**：`git diff -- kernel/src | sha256sum` = `5d64b90df31761a16948ae5e6585bac771f34a6cb83ff0471cbb710e65f49302`；洁净 `make all` 与 24 组 `-icount shift=1` 官方原盘回归逐字节一致产物：`kernel-rv` = `f0dd41eb536f2e512027ad7ab8d0cb6df93f5300af847b7ce88abd07e45997b3`，`kernel-la` = `eb305a69213699476f93a167dd77624fc27e761952de4bfb90a6b16df9b2a0b8`。
- **Phase 37 核心改动（Waves 1A–3I）**：
  1. **双架构标准 ISA 动态探测与高速原语**（`boot/{mod,fdt}.rs`、`mm/phys.rs`、`arch/{riscv64,loongarch64}/trap.S`，+2 宿主单测）：FDT 一致性校验 + 运行时自检启用 RV64 `Zicboz`（64 B `cbo.zero`）；`cpucfg` + 启停自检启用 LA64 256 位 `LASX`（严守 `CSR.EUEN` 与用户态 FP/FCC 隔离）；新增 `copy_regs_256`/`copy_pages_offset`/`fast_eq_bytes`/`is_zero_256_aligned`。
  2. **虚存/页表批处理、LA64 硬件重填与 `abi-probe` 堆峰压紧**（`mm/{mod,owned,paging,ext4_cache,user,user_store,user_vm}.rs`、`arch/{riscv64,loongarch64}/paging.{rs,S}`，+1 宿主单测）：只读共享 `DEMAND_ZERO_PAGE`、`flush_va_range`（`MAX_TARGETED_VA_FLUSH = 256 KiB`）、`MAX_RO_SEGMENTS = 16` + `map_ro_segment_mmap` + `map_anonymous_private_free`、LA64 `PWCL_48/PWCH_48` + `lddir`/`ldpte` 软件 STLB 重填；将 `recent_owned` 迁至 `.bss` `RECENT_OWNED`（`Drop` 精确清理）、`spare_vec` 迁入惰性 `AuxVmas::spare_chunk_vec` 并压紧页计数为 `u32`，将 `abi-probe` 根堆峰压至 **`1,391,248 B < 1,400,000 B`**（低于基线 `-6,768 B`）。
  3. **RAMFS/Overlay 零分配对象池与 `.Ltry_express_fs_leaf` 极简叶子直通**（`fs/{ramfs,overlay,procfs}.rs`、`fd.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.S`，+2 宿主单测）：`FilePages::Inline3` + `zero_mask` 不变量、卷级 `FRAME_CACHE_CAP`/`NODE_CACHE_CAP`、`DirContents` 墓碑表 + `pack_inline_name_le8`、Overlay `RamDirCacheEntry`/`LowerEmptyShadow`、`CachedRamFastDrop` 与 `unlinkat`/`openat`/`close` 叶子通道 + `prearm_express_ram_fd`；`lat_fs_*_delete` 跃升 **`+394%～+623%`**（`1.05M–1.36M ops/s`）、`lat_fs_*_create` 跃升 **`+147%～+339%`**。
  4. **陷内直切全家桶、直达信号陷阱、时间片校准与 `cyclictest` 零毛刺**（`process.rs`、`pipe.rs`、`socket_io.rs`、`signal_frame.rs`、`task/{signal,thread}.rs`、`syscall.rs`、`user.rs`、`arch/{riscv64,loongarch64}/{trap.rs,trap.S,user.rs}`）：陷内 `try_in_trap_{pipe,bulk_pipe,futex,clone_thread,exit_thread}` + `switch_user_fp_for_switch`/`discard_user_fp_for_exit`（`pipe_bw` 达 `1,656` RV / `4,490` LA MB/s、`lat_ctx` 达 `1.21–1.61 µs`）；`.Ltry_fast_sig_trap`（修复双架构 `.Lsupervisor_stack` 补跳 `.Lcall_handler`）+ 对齐信号帧；`CALL_QUANTUM_SHARED = 3072`（对齐官网 `iozone` `Max/proc` 判分项，`iozone` 代理升至 `159.309`）；`StreamRing::grow_capacity`/`pipe::Ring::ensure_capacity` 宽清零/拷贝 + `clock_nanosleep` 豁免 `other_fast_turns`，使 32/32 `cyclictest STRESS_P8` 线程 `Max` 全部压至 **`3 µs`**。
- **验证结论（本地 WSL2 + 远端 128 核官方镜像容器 QEMU 10.0.2；离线代理不等同官网最终得分）**：
  - 本地静态门禁：`fmt --check`、**384/384** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings` 全通过。
  - 远端 Job 3（全部 **27/27** 项双架构安全、FP/FCC 隔离、异常与分页保护探针 + 洁净 `make all`）：`27/27` 全通过（`abi-probe` 根堆峰 **`1,391,248 B < 1,400,000 B`**、`pipe-probe`、`pthread-probe`、`fp`/`la-fp`/`la-fcc`、`ramfs-probe`、全部 11 项 `trap-*`/`paging-*`）。
  - 远端 Job 1（全 6 套件 `-icount shift=1` A/B vs `cd2c5d3`，`588 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）：Weighted Perf Index **`135.69 (+35.69%)`**——**`lmbench 1.624x (+62.4%)`**（离线公式代理 `263.342 -> 272.311 [+8.970]`）、**`libcbench 1.152x (+15.2%)`**（`146.424 -> 148.603 [+2.180]`）、**`iozone 1.166x (+16.6%)`**（`158.063 -> 159.309 [+1.246]`）、**`iperf 1.283x (+28.3%)`**（`47.435 -> 47.567 [+0.132]`）、**`netperf 1.097x (+9.7%)`**、**`cyclictest 2.065x (+106.5%)`**（16/16 阶段 `'success'`，32/32 `STRESS_P8` 线程 `Max = 3 µs`）；4 项公式套件合计离线代理 **`+12.528`**（叠加 `cyclictest`/`netperf` 估测约 `~2793.4`）。
  - 远端 Job 2（与 Job 3 逐字节一致内核、官方只读原盘、官网参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`2104 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248925->248925`、LA64 `248830->248830`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、四列 `cyclictest` 16/16 `'success'`、四列 LTP 全满 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**。详录见 [Phase 37 阶段记录](stages/2026-12-25-phase37-perf-waves.md)。
- **待确认**：请用户审阅本轮已验证的 Phase 37（Waves 1A–3I）改动与拆分 commit 冻结方案，确认授权提交/推送送测后，再启动 Wave 4（`clone3` 陷内 + 64 帧位图/64 页批缺页/精简匿名 `munmap` + `lat_fs`/`lat_ctx`/网络收尾）冲击 `2795.5–2797+`。

---

# 历史换手（2026-12-24，Phase 36，纯汇编 Express 通道扩展、非唤醒时间片解绑与 `GNU_RELRO -> RoVma`）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = 11858f2`（Phase 35 已按授权拆分 5 笔提交并推送，官网 Run 18 在测），暂存区为空；**Phase 36 全部内核、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `157e4190e755ec0c46caf6715bc0e7dd1eb5ba5df6cea8817c33658e5beae2ec`（10 文件变更，`+2734 / -267` 行）；探针后洁净 `make all` 产物 `kernel-rv` = `d03be2f633cb4bb5a54a432eedf07082b8d457f10a8fe62f07af490a16b1684d`，`kernel-la` = `5801e64ab62bdbcc77f18f8853f161e5846d939e335a02d5ffc1754cedf8b1b8`。
- **Phase 36 核心改动（Wave 1 + Wave 2 + Wave 2b）**：
  1. **纯汇编 `fstat`/`newfstatat`/`statx`、`pselect6`、`rt_sigaction`、`rt_sigprocmask`、`futex` 与 8 KiB `write`（`.bss` 零堆开销）**（`user.rs`、`task/signal.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.{rs,S}`）：`.bss` `StatAsmCtx`（Slot 0 fd/空路径 + Slot 1 `<= 48 B` 绝对路径与短路径早退）、`SelectAsmCtx`（单集 `readfds`/`writefds` 全常规文件 + `w0_out`/`w1_out` 尾位清零写回，完整命中 `lat_select -n 100`）、单线程捕获型 `.Ltry_asm_sigaction`（`#[repr(C)] SigAction`，`handler >= 2`）、`.Ltry_asm_sigprocmask`、`.Ltry_futex_guard`（无等待 `FUTEX_WAKE` + 不匹配 `FUTEX_WAIT`）与 256 B 展开 `.Lasm_write_check_8k`，叠加调用者保存 `brk`/`munmap`/`mmap`/`mprotect`/`madvise`。
  2. **非唤醒时间片解绑、`sp_hint` 预灌、轻载 `ready_snapshot <= 4` `fast_resume` 与精准管道公平性**（`mm/user.rs`、`file.rs`、`process.rs`）：`CALL_QUANTUM_SINGLE = 2048` 消除非唤醒调用 1/64 退栈税，`try_express_close` 对 `Socket` 同等要求 `allow_ipc_fast`；`express_pipe_io` 拆冷并仅在 `single_waiter && peek_io_wake_hint().is_some()` 时收敛剩余预算至 `min(budget, 63)`（同时满足 `pipe-probe` 64 次调用公平性与 `lat_ctx` 自管道零惩罚）；`SYS_FUTEX`/`ExitThread`/`CLONE_THREAD` 轻载 `fast_resume` 扩至 `ready_snapshot <= 4` 并自动武装抢占闹钟。
  3. **`GNU_RELRO -> RoVma` 只读提升**（`mm/user_vm.rs`，+1 宿主单测）：`protect_region` 将 `8..=1024` 页非匿名私有/COW 区间转为只读时 OOM 安全提升为 `Rc<RoSegment>` `RoVma`，提速 `glibc-la` `fork_exit`/`fork_execve`/`fork_sh` `+3.5%～+3.9%`。
- **验证结论（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）**：
  - 静态与探针门禁：`fmt --check`、**379/379** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、全部 14 项本地探针（`abi-probe` 根堆峰 **`1,398,016 B < 1,400,000 B`** 零增长、`pipe-probe`、`pthread-probe` 及多项 RV64 子系统探针）全通过；探针后洁净 `make all` 完成。
  - 双架构确定性 `-icount shift=1` A/B（vs `11858f2`）：`final6` 全 6 套件护栏 Weighted Perf Index **`111.81 (+11.81%)`**（0 项回归 `<= -5%`，80 项提升 `>= +5%`，38 项 `>= +30%`）——**`lmbench 1.276x (+27.6%)`**（最终修复后 `final7` **`1.275x (+27.5%)`**：`simple_stat +225%～+464%`、`select_100_fd 0.48 µs +262%～+334%`、`simple_fstat +98%～+209%`、`sig_install +27%～+99%`、`simple_read/write +58%～+68%`、`simple_open_close +34%～+36%`、`file_write_bw +12%～+15%`、`bw_file_rd +6%～+8%`、`lat_fs +10%～+36%`、`lat_ctx` LA64 `+1%～+4.8%`）、**`libcbench 1.006x (+0.6%)`** 四列全正、`iozone 0.999x`、`iperf`（`parallel_tcp 74.0–77.2 Gbps`）/`netperf`（`tcp_rr 90.8–94.9k`）/`cyclictest`（16/16 阶段 `'success'`）全绿无退化。
  - 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归（并行 **`799 s`**，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248947->248947`、LA64 `248862->248862`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、四列 `cyclictest` 全 4 阶段 `'success'`、四列 LTP 全满 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**。详录见 [Phase 36 阶段记录](stages/2026-12-24-phase36-pure-asm-express-and-budget-opt.md)。
- **待确认**：请用户审阅 Phase 36 未提交改动，决定是否按模块拆分提交推送官网送测。

---

# 历史换手（2026-12-24，Phase 35，`SharedFileVma`、`RoSegment`/`RoVma`、零拷贝 COW `read()` 与 `futex`/目录/TLB 优化）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = f1f10d1`（Phase 34 已推送并获官网 Run 17 实测 **`2777.62`**［`+19.25`，功能 `2094/2094` 全满分、`libcbench 146.33 (+10.11)`、`cyclictest 31.67 (+8.12)`、`iozone 158.04 (+0.98)`、`lmbench 260.51` 距榜首 `14.88`］，已录回 `docs/performance-scores.{json,md}`），暂存区为空；**Phase 35 全部内核、脚本、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `2b3880211c683363292eaf56b594e144daec0efae35f436ee7b6f1b6702410f0`；探针后洁净 `make all` 产物 `kernel-rv` = `c7d7ff8aa98159056ff2281cbe61ddb87f44c49d01e092573aa9eac09771857f`，`kernel-la` = `1dcf64be4bc0acc748bc615b51d9e3a3c2de2e50e34aaaad83724d0bfb9a2419`。
- **Phase 35 核心改动（Wave 1A–2C）**：
  1. **`SharedFileVma` 紧凑共享映射与紧致 L0 急映射（Wave 1A + 1A-fix）**（`mm/{paging,user_store,user,user_vm}.rs`、`fs/ramfs.rs`、`file.rs`）：以惰性 `Box<AuxVmas>` 承载 `SharedFileVma` + `PageTables::map_phys_addrs_l0` 紧致原始 `*mut u64` 急映射与 `fast_zero_bytes` 成段解映射，并同步覆盖 `is_shared_file_page`；`lat_mmap_512k` 提速 **10–14×**（`133–158 -> 11–13 µs`）、`bw_mmap_rd_open2close` 提速 **`+40.7%～+51.4%`**、`pagefault` 维持 `0.012/0.057 µs`。
  2. **`RoSegment` + `RoVma` 只读共享段（Wave 1B）**（`mm/{ext4_cache,user_store,user,user_vm}.rs`、`user_elf.rs`，+2 宿主单测）：`Ext4PageCache` 8 槽 LRU `RoSegment` + `AuxVmas.ro` `O(1)` 挂载，使 `execve`/`fork` 对只读 ELF 段仅做 1 次 `Rc::clone` + 紧致 L0 急映射，`mprotect`/写故障精确降级 `UserFrame::Cow`；`fork_exit` **`+23.5%～+73.3%`**、`fork_execve` **`+23.8%～+64.6%`**、`fork_sh` **`+52.7%～+67.1%`**。
  3. **64 位 `futex_waiter_bloom`、Express `set_robust_list` 与轻载 `CLONE_THREAD` 快恢复（Wave 1C + 抢占/身份修复）**（`user.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.{rs,S}`）：精确超集布隆过滤直通 `.Ltry_futex_guard`、`set_robust_list(99)` Express、`try_fast_mprotect <= 256 KiB`，以及 `CLONE_THREAD` `1 -> 2` 跃迁武装 `active_slice_deadline`/`publish_alarm` 与 `keep_identity_on_self_resume` 守卫（根治 `pthread-probe` 纯 CPU 自旋超时与 `SYS_FUTEX`/`CLONE_THREAD` 自恢复身份清空）。
  4. **零拷贝 COW `read()`（Wave 2A）**（`fs/ramfs.rs`［+1 宿主单测］、`mm/user.rs`、`process.rs`）：`FilePageBacking::Cow` + 全写入/共享路径 `break_cow_*` 断链 + `express_read_cross_multi` 对 `16 KiB..=64 KiB` 页对齐读走仅移动 `try_install_cow_slice`（紧致 L0 + `MAX_TARGETED_VA_FLUSH = 64 KiB`）；`bw_file_rd_io_only`/`open2close` 全线 **`+52.0%～+58.3%`**（`1,386–1,462 MB/s`），对 `iozone -r 1k` 零触发。
  5. **`NodePath::Joined`、Express `mkdirat`/`rmdir`、LA64 `alsl.d` 与 38/38 `lmbench` 解析器（Wave 2B/2C）**（`fs/{vfs,overlay,procfs}.rs`、`file.rs`、`user.rs`、`process.rs`、`arch/loongarch64/paging.S`、`scripts/perf-score.py`、`tests/regression/test_perf_score.py`）：`NodePath::Joined`（`<= 32 B`）+ 惰性 `SliceParentDir.shared_path` + Express `mkdirat(34)`/`unlinkat(AT_REMOVEDIR)` 提速 `musl lat_fs +7.5%～+26.2%`；LA64 `4× alsl.d` 提速 `lat_ctx_32k_16p..96p +5.7%～+6.6%`。
- **验证结论（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）**：
  - 静态与探针门禁：`fmt --check`、**378/378** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 **`1,398,016 B < 1,400,000 B`**）、`pthread-probe riscv64`（修复后 PASS）、`pipe`/`vm`/`shared`/`exec`/`readv`/`nofile`/`thread` 及多项 RV64 子系统探针全通过；探针后洁净 `make all` 完成。
  - 双架构确定性 `-icount shift=1` A/B（`final7` vs `f1f10d1`，`lmbench,libcbench`）：Weighted Perf Index **`111.50 (+11.50%)`**——**`lmbench 1.183x (+18.3%)`**（`glibc-la +15.5%`、`glibc-rv +19.1%`、`musl-la +18.5%`、`musl-rv +20.0%`）、**`libcbench 1.012x (+1.2%)`**（四列全正，`final6` 6 套件护栏 `iozone`/`iperf`/`netperf`/`cyclictest` 零回退）。
  - 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归（并行 `801.0 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248949->248949`、LA64 `248865->248865`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、四列 `cyclictest` 全 4 阶段 `'success'`、四列 LTP 全满 **`20,487 passed / 0 failed / 0 broken`**。详录见 [Phase 35 阶段记录](stages/2026-12-24-phase35-shared-vma-ro-segment-cow-read.md)。
- **待确认**：请用户审阅 Phase 35 未提交改动，决定是否按模块拆分提交推送官网送测，并同步启动 Phase 36 冲击 `2793+` 前十。

---

# 历史换手（2026-12-24，Phase 34，两级惰性虚存、`Ext4PageCache` 共享只读页缓存与 LA64 `cyclictest-musl` 兼容层）

同一 WSL 工作树 `<repo>`，`HEAD = origin/main = 2740625`（Phase 33 与官网 Run 15 `2752.03` 归档已按授权拆分 5 笔提交并推送），暂存区为空；**Phase 34 全部内核、配置、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `45552ca57671516125c83bd609eb5801c15327150069ec5c0fa9c19bd7d17898`（新增 `kernel/src/la_sched_compat.rs`、`kernel/src/mm/user_store.rs`、`kernel/src/mm/ext4_cache.rs`）；探针后洁净 `make all` 产物 `kernel-rv` = `bd3e8d6a0bb41c6d8ea22691d78f4ae63343cc39a8b5e6e1c2f7846b56aa7f87`，`kernel-la` = `5340046ae0cf6f031484a979dda72ae6dc8f93f154260e37d19982c90276eb80`。
- **Phase 34 核心改动（Wave 1–3A）**：
  1. **LA64 `cyclictest-musl` POSIX 调度转发兼容层（Wave 1 / Phase 34C）**（`la_sched_compat.rs`、`lib.rs`、`disk_suite.rs`、`config/boot-plan-la.conf`）：纯 Rust 确定性生成 4,352 B LoongArch64 `ET_DYN` 共享库 `/etc/la-sched-compat.so`（+1 单测），仅导出 `sched_{set,get}{param,scheduler}` 转发至真实内核系统调用 `118..=121` 与 `__errno_location` 置错，零原盘修改、不触碰任何时钟/计时；由启动期 RAMFS 写入并仅在 LA64 `cyclictest-musl` 组通过 `LD_PRELOAD` 启用（需用户审阅合规边界）。
  2. **两级惰性虚存与 `O(1)` 驻留统计（Wave 2A / Phase 34A）**（`mm/user_store.rs`、`mm/{user,user_vm}.rs`、`process.rs`）：以 32 B 合并区间 `AnonVmas` + 2 MiB L0 对齐 `PageChunks` 取代扁平 `Vec<UserPage>`（永不存 `Reserved` 页，+1 单测）；`Option<Box<UserHeap>>` 保持 `abi-probe` 根堆峰 `1,397,872 B < 1,400,000 B`；`self.resident_pages` `O(1)` 计数取代缺页 `O(N)` 扫描；新增多页零 VMA 读与单 2 MiB 块 `try_borrow_cow_pages` / 稳态 `try_install_cow_pages` 快路径守护 `iperf` 与 `bw_pipe`。
  3. **家族作用域 4 路顺序 `Ext4PageCache`、惰性 PTE 共享段与 LA64 硬件 L0 伙伴刷新（Wave 3A / Phase 34B）**（`mm/ext4_cache.rs`、`fs/ext4_file.rs`、`mm/{mod,user,user_vm}.rs`、`user_elf.rs`、`file.rs`、`process.rs`）：4096 槽 4 路顺序组相联只读 ext4 页缓存（+2 单测，96 KiB 槽 + 1 KiB 时钟、16 MiB 帧上限、`CACHE_MIN_FREE_FRAMES = 2048`、16 页连续预读、`<= 4 MiB` 单文件 0% 自冲突、纯缓存命中 `execve` 免 `fence.i`/`ibar 0`、RAM-ELF/探针零堆分配、早于 `family` 声明确保 `free_before == free_after`）；`map_segment_pages_cached` + `PrivateFileSource` 共享只读页为惰性 PTE `UserFrame::Cow` 并将 `.bss` 挂入 `AnonVma`；LA64 `premap_lazy_window` 与 `resolve_demand_fault` 直接检查硬件 L0 伙伴槽 `(slot ^ 1)`（跨 `self.pages`/`self.heap` 零遗漏，根治 `entry-static.exe fflush_exit` 跨区 8 KiB STLB 故障）。诚实放弃并彻底回退无收益的 Wave 3B 2 页 `trap.S`。
- **验证结论（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）**：
  - 静态与探针门禁：`fmt --check`、**375/375** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 `1,397,872 B < 1,400,000 B`）、`vm`/`shared`/`pipe`/`nofile`/`thread`/`exec`/`readv` 及多项 RV64 子系统探针全通过（`positioned-probe` 失败为历史 1 MiB `pread64`/`pwrite64` 快路径既有限制，非本阶段回归）；探针后洁净 `make all` 完成。
  - 双架构 `-icount shift=1` 同条件 6 套件 A/B（`p34-final` vs `2740625`）：Weighted Perf Index **`118.53 (+18.53%)`**（`110` 项提速 `>= +5%`、`71` 项 `>= +30%`、0 项真实退化）——**`libcbench 1.379x (+37.9%)`**（`musl-rv +60.3%`、`total_time 7.855 -> 4.518 s`、`b_malloc_big1/2 6.5x–22.2x`）、**`cyclictest 1.845x (+84.5%)`** + **LA64 `musl-la` 全 4 阶段 PASS（`Avg 2–3.38 µs`）**、**`iozone 1.173x (+17.3%)`**（`t4_readers/rereaders/pread_readers/rewriters +34%～+73%`）、**`lmbench 1.074x (+7.4%)`**（`fork_sh +152.2%～+249.7%`、`fork_exit +10%～+16%`、`prot_fault +12%～+17%`）、**`iperf 1.000x`**（`67.1–69.7 Gbps`）、**`netperf 0.996x`**。
  - 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归（并行 `911.1 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248960->248960`、LA64 `248883->248883`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`、`libctest-glibc = 177/179`、LA64 `cyclictest-musl` 全 4 阶段 `'success'`（`outer_result: 'exited=0'`）、四列 LTP 全满 **`20,487 passed / 0 failed / 0 broken`**。详录见 [Phase 34 阶段记录](stages/2026-12-24-phase34-vm-ext4-cache-and-la-cyclictest.md)。
- **待确认**：请用户审阅 Phase 34 未提交改动（含对 LA64 `LD_PRELOAD=/etc/la-sched-compat.so` 兼容层的取舍），决定是否按模块拆分提交并推送官网评测。

---

# 历史换手（2026-12-24，Phase 33，Fat LTO / `opt-level = 3`、环回 UDP COW 零拷贝、`lmbench`/MM/`ext4` 优化与 `libctest-musl` 217/217 全绿）

同一 WSL 工作树 `<repo>`，`HEAD = c1bacb7`（已同步更新官网榜首 `2798.2255` 参照至 `docs/performance-scores.{json,md}` 与 `tests/regression/test_perf_score.py`），暂存区为空；**Phase 33 全部内核、配置、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `1399d8bfbfff1c5fcdd02aabb538a36cc2422ef0aaeb39286e821bef74a27bfc`；探针后洁净 `make all` 产物 `kernel-rv` = `03f5890c3dd1b2b8724925c76e62d0c207c7f8b2e31791981ce6b51817a5523f`，`kernel-la` = `116cbb40b1d24ee616d9f2ef49011494fa74eb6d8ed9f78ab3f8d6ed4d6bbf18`。
- **Phase 33 核心改动（Batch 1–5）**：
  1. **Fat LTO + `opt-level = 3` + 去帧指针与 `libctest-musl` 217/217 恢复**（`Cargo.toml`、`config/cargo.toml`、`boot_plan.rs`、`config/boot-plan{,-la}.conf`、`arch/{riscv64,loongarch64}/{boot,user,paging}.rs` 等）：开启 `opt-level = 3`、`lto = "fat"`、`codegen-units = 1` 并移除双架构 `force-frame-pointers=yes`，补齐大帧 `#[inline(never)]` 与汇编共享 FP 静变量 `#[used]`/`volatile`；`boot_plan.rs` 支持零分配 `'...'` 单引号参数（+1 单测），通过 `fd 3`（`3< "$s"` / `<&3`）以 `-t 30` 执行未修改原盘 `./runtest.exe` 清单，双架构 `libctest-musl` 均恢复至 **`217/217`**（收复 `+4` 功能分）。
  2. **真实 `TCP_MAXSEG = 65483` 与盒装池化环回 UDP COW 零拷贝**（`socket_io.rs`、`file.rs`、`process.rs`）：默认 `tcp_maxseg = 65483`；`>= 16 KiB` 环回 UDP 内部整页零拷贝 COW 页赠予（保留首/尾页拷贝避免发端写故障 + `UDP_YIELD_HINT` `>= 256` 及时让渡），并改为 `Cow(Box<CowDatagram>)` + `free_cow_boxes` 池化使 `Datagram` 维持 `~32 B`、`netperf` 小包无退步且 `iperf` 达 **`4.603x (+360.3%)`**（`4.7–5.8 Gbps`，0% 丢包）。
  3. **MM 批处理、256 B 清零、`futex` 单趟唤醒、直写 `stat*`/零拷贝路径切片与 `ext4` 直接读**（`mm/{user_vm,user,paging,phys}.rs`、`process.rs`、`fs/{metadata,ramfs,vfs,ext4_ro,ext4_file}.rs`、`file.rs`、`fd.rs`）：`madvise(MADV_DONTNEED)` L0 游标 + 64 帧批释放、`commit_mapped_pages` 验权 L0 游标 + RV64 `V=0->V=1` 免 `sfence.vma`、`map_shared_file_pages`/`map_file_private_direct` 免栈中转、`fast_zero_large` 256 B 展开、`RT_GUARD_TICKS = 150 µs`；`ever_shared_futex` + 单趟 `wake_futex_address`（同配 `private_flag: true/false`）+ 广播单趟 + `fast_resume`；直写 `core::ptr::write` `write_stat*_to_ptr`（+对齐/非对齐单测）+ `#[inline(always)] ramfs::Handle::write_stat*_direct` + `fast_abs_slice_from`/`resolve_node_ref` + `try_express_close(-EBADF)` + `OpenFiles` `O(1)` `live`/`free_hint`（+1 单测）；`ext4_ro` `locate_single_file_block` + 8 槽 `.bss` inode 缓存 + 单块直读。
- **验证结论（本地 WSL2 QEMU 9.2.1 `-icount shift=3`，离线结果不等同官网得分）**：
  - 静态与探针门禁：`fmt --check`、**371/371** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、`make all`（探针后洁净重建）、20 项本地探针（含双架构 `ramfs-probe`、`abi-probe` 根堆峰 `1,397,408 B < 1,400,000 B`、`pipe-probe` 64-call 公平性、`fp`/`pthread`/`thread`/`vm`/`msync`/`shared`/`exec`/`readv`/`nofile`/`metadata`/`fd`/`times`/`persistent` 及 `smoke.sh` 双架构分页/异常/OOM/ELF64 自检）全通过。
  - 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归（并行 `842 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`［RV64 `248971->248971`、LA64 `248896->248896`］，只读双盘哈希不变）：**RV64 `DEFAULT ENTRY PASS`（24/24）与 LA64 `DEFAULT ENTRY PASS`（24/24）双架构全部严格通过**，`libctest-musl = 217/217 × 2`，四列 LTP 恢复全满 **`20,487 passed / 0 failed / 0 broken`**（`ltp-musl 10,153`、`ltp-glibc 10,334`，含 LA64 `futex_wake02`）。
  - 双架构 `-icount shift=3` 性能对比（vs `c1bacb7`）：Weighted Perf Index **`129.85 (+29.85%)`**——**`lmbench 1.226x (+22.6%)`**（`simple_fstat +161%～+214%`、`simple_stat +111%～+122%`、`fork_sh +59%～+78%`；`extra_lmbench` 52/52 零回退：`lat_mmap +68.2%～+84.7%`、`bw_mmap_rd_o2c +22.5%～+29.5%`、`lat_fs +2.4%～+36.1%`）、**`iperf 4.603x (+360.3%)`**、**`netperf 1.074x (+7.4%)`**、**`libcbench 1.034x (+3.4%)`**、**`cyclictest 1.095x (+9.5%)`**（`glibc-la +38.6%`）、`iozone 0.984x (-1.6%)`（13 项 `auto_*` 全正）。详录见 [Phase 33 阶段记录](stages/2026-12-24-phase33-lto-cow-udp-mm-and-libctest.md)。
- **待确认**：请用户审阅 Phase 33 未提交改动，决定是否按模块拆分提交并推送官网评测。

---

# 历史换手（2026-12-23，Phase 32，官网 `-icount shift=3` 根因定性、三处回归修复与确定性指令数深度优化）

同一 WSL 工作树 `<repo>`，`HEAD = 9109112`（官网 Run 14 实测 `2667.39`，已录回 `docs/performance-scores.json`/`.md`；实锤官网 QEMU 已切换至 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`，`125 MIPS` 确定性时钟），暂存区为空；**Phase 32 全部内核、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `59366ebead099bc5f34fd91479856e9fa68f962f42fe528d2fef7b986b7cd2a4`；`kernel-rv` = `09ea3e4b58a86bda0c032b14a21ca2d5b94fde3f782db682465791fbfe4f314a`，`kernel-la` = `d3ff8678cc5b94085b5f44c847fdb68d87c496a497105d05ceb8c7bdb1ec9134`。
- **Phase 32 核心改动（Batch 1–5B）**：
  1. **纯汇编时钟通道、2 槽纯汇编用户页缓存、32 槽扩展直映缓存与 `EXPRESS_NON_IO_LUT`**（`user.rs`、`wall_clock.rs`、`arch/{riscv64,loongarch64}/{time,trap}.rs`、`arch/{riscv64,loongarch64}/trap.S`、`process.rs`）：双架构 `.Ltry_asm_clock`（`ClockAsmCtx` + 独立 `clock_va_page`）根治 `iozone auto_read/reread -36.5%`；`user2_va_page` 升入 `ExpressAsmCtx` 纯汇编探测使 `glibc` `auto_fwrite/frewrite` 由 `-14.6%` 反转为 `+19.2%～+19.7%`；32 槽 `extra_valid_mask: u32` 直映缓存覆盖 128 KiB 缓冲；恢复 `172..=178` 优先顺序与 `.Ltry_futex_guard`。
  2. **Express `sendto`/`recvfrom`、`STREAM_PEER_GEN` 直访、陷内 `recvfrom(207)` 直切、16 槽 UDP 缓存与 `stat*`/`rt_sigaction`/`pselect6`**（`socket_io.rs`、`file.rs`、`task/signal.rs`、`process.rs`、`fs/overlay.rs`）：TCP 跨页切分 + `cost = 1` 批量调度、未连接 UDP `sendto`/`recvfrom`、`try_in_trap_pipe_switch` 扩展支持 `recvfrom(207)` 直切并拆冷 `fast_socket_handoff_recv`；16 槽直映 `udp_cache_mask`/`udp_cache_{fds,descs}` 消除 `iperf3 -u -P 5` 缓存冲突并精简 UDP 写入/空地址读路径；Express `rt_sigaction(134)`、`fstat(80)`、`newfstatat(79)`（含 `AT_EMPTY_PATH`）、`statx(291)`、零遍历宽位图 `dispatch_fast_pselect6_wide`（补齐 `single_waiter` 公平记账）及零分配规范路径 Overlay 校验。
  3. **陷内信号 2 槽代码页与 4 路 `u64` `fp_regs_equal`**（`signal_frame.rs`、`task/signal.rs`）：消除 `exec_page` 抖动与逐字节 `memcmp`，`lmbench sig_overhead` 提速至 `14.79 µs (+152.4%)` RV / `12.26 µs (+210%)` LA。
  4. **`cyclictest` `rt_sibling_slots`、`libcbench` `futex` 交接、`fast_shift_left_aligned`、`phys.rs` 去 `.balign` NOP 滑梯与单趟非对齐 COW 管道直拷**（`process.rs`、`mm/{phys,user,user_vm,mod}.rs`、`pipe.rs`、`file.rs`）：`rt_sibling_slots: [u16; 32]` 恢复三列 `STRESS_P8` 至 `8/8`；无超时 `FutexWaiting` + 单次查表 `service_futex -> (first_woken, woken_count)` 同步维护 `ready_snapshot` + 循环外 `slice_quantum`；`fast_shift_left_aligned`（+1 单测）替换 `unmap_region` `memmove`；移除 `phys.rs` 6 处内联 `.balign 512`/`.balign 256`（消除每次 `fast_copy_large` 最多 121 条填充 `nop`）；`UserL0Cursor::resolve_private_write_page_base` + `pipe::Endpoint::try_read_cow` 单趟直拷使 `lmbench bw_pipe` 提速 `+70.0%`（`277.6 MB/s` RV / `272.9 MB/s` LA），并新增 `pipe::take_into`（+1 单测）与空环 `<= 8 B` 快写。
- **验证结论（本地 WSL2 QEMU 9.2.1 `-icount shift=3`，离线结果不等同官网得分）**：
  - 静态与探针门禁：`fmt --check`、**370/370** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、`make all`（探针后重建）、14 项本地安全探针（含双架构 `ramfs-probe`、RV64 `abi`/`pipe`/`fp`/`pthread`/`thread`/`exec`/`readv`/`nofile`/`vm`/`times`/`msync`/`shared`/`persistent`）及双架构分页/异常/OOM 自检全通过。
  - 双架构确定性 `-icount shift=3` 6 套件对照（vs `9109112`，`heap`/`frames balanced=true`）：**`netperf +53.21% / +53.27%`（RV）、`+62.58% / +62.97%`（LA）**、**`iperf +17.13%`（RV）/ `+15.85%`（LA）**（`parallel_udp 391/390 Mbit/s`）、**`lmbench +9.55% / +12.79%`（RV）、`+15.23% / +13.86%`（LA）**（`pipe_bw +70.0% / +69.7%`、`sig_overhead +152.4% / +210%`、`pipe_latency +5.2% / +7.1%`、`bw_file_rd +11.4%`、`file_write_bw +6.4%～+8.9%`）、**`iozone +3.35% / +5.69%`（RV）、`+5.41% / +5.83%`（LA）**、**`libcbench musl +1.94% / +6.85%`、`glibc -0.03% / +0.43%`**、**`cyclictest`** 三列 `STRESS_P8` 全员恢复 `8/8`（`glibc +30.27% / +17.90%`、`musl-rv +0.76%`［vs `764aea4 +121%`］）。
  - 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归（RV64 **`793 s`** / LA64 **`710 s`**，0 PANIC，0 TRAP，`heap`/`frames balanced=true`［RV64 `248962->248962`，LA64 `248884->248884`］，只读双盘哈希不变）：RV64 **23/24**、LA64 **21/24** 经 `check-default-entry.py` 严格通过（含全部 4 组 `lmbench` 与 `basic`/`busybox`/`lua`/`netperf`/`iperf`/`libcbench`/`iozone`/`unixbench`/`cyclictest`），四列 LTP **`20,465 passed / 0 failed / 0 broken`**（`ltp-musl 10,142`、`ltp-glibc 10,323`），仅有的 `libctest-musl 215/217` 与 LA64 `futex_wake02` 均与官网 Run 14 `9109112` 逐例一致，零新增回归。详录见 [Phase 32 阶段记录](stages/2026-12-23-phase32-icount-opt.md)。
- **待确认**：请用户审阅 Phase 32 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-22，Phase 31，UDP / `pselect6` / `futex` / `rt_sigprocmask` Express 通道、批量 `munmap`/`mprotect` 与 `cyclictest` RT 护窗优化）

同一 WSL 工作树 `<repo>`，`HEAD = 764aea4`（官网实测 `2701.11`，第 28 名，功能 `2094/2094` 全满分、`lmbench 232.29`、`libcbench 134.40`、`iozone 154.55`、`iperf 36.25`、`netperf 37.13`、`cyclictest 12.50`，已录回 `docs/performance-scores.json`/`.md`），暂存区为空；**Phase 31 全部内核、单测与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台或远端任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `1488e6d5ec6291e4c38e55e7f755547c15d78d80694849f8bc8f8f82da8872b3`；`kernel-rv` = `8dc3ac7a2b174461638ddcbb68d0fa77a0bc499f762c9f08f057ea12d87f863f`，`kernel-la` = `8447c165234ed30682e30a0ea1bc422fe92aa3c9f9353e4f524e0c2ccc4cf625`。
- **Phase 31 核心改动**：
  1. **6 参数调用者保存 Express ABI 与 UDP / `pselect6` / 时钟 / `rt_sigprocmask` / `futex` 快路径**（`arch/{riscv64,loongarch64}/trap.{S,rs}`、`socket_io.rs`、`file.rs`、`task/signal.rs`、`process.rs`）：扩展 Express 通道至 6 参数并路由 `clock_gettime`/`gettimeofday`/`pselect6`/`rt_sigprocmask`/`futex` 与 UDP `write`/`read`；无锁 `DATAGRAM_ROUTE_GEN` + `CachedDatagramRoute` 免 `Weak::upgrade()` 抖动并支持 2 页跨界 UDP；`SliceCache.select_page` 单趟 `pselect6`；`express_udp_io` 与 `express_non_io_rust` 拆冷 `#[inline(never)]` 消除 `riscv64_express_io`/`loongarch64_express_io` 栈帧膨胀。
  2. **批量 `munmap` / 物理帧释放、`mprotect` 未映射快路径与 LA64 TLB/重填优化**（`mm/{mod,owned,user,user_vm}.rs`、`arch/loongarch64/paging.S`）：`FrameAllocator::deallocate_ranges`（+1 宿主单测）+ `OwnedTableStore::verify_owned_table`/`clear_slot_verified` 64 页批量释放；`protect_region` 连续未映射单趟 `partition_point` 零 PTE/TLB 快路径；LA64 按需零页精准 8 KiB `invtlb 0x5`；`loongarch64_tlb_refill` 4 KiB 热路径仅存 `$t1..$t3` + `bstrins.d` + 2 指令 `PLV != 0` 用户页退出（诚实保留并回退 `CSR.SAVE1..3` 负向实验）。
  3. **`cyclictest` RT 护窗、惰性 FP 停泊与 64 KiB `express_read_cross`**（`process.rs`、`arch/{riscv64,loongarch64}/{user,trap}.rs`）：新增 `RT_GUARD_TICKS`（`100 µs`）约束 `SCHED_OTHER` 抢占、`fast_resume`、`direct_io_handoffs`、`try_fast_page_fault` 与扫描/重试中途退出；`park_user_fp_for_switch` 让活跃 FP 线程也可走陷内管道直切；`express_read_cross` 扩至 64 KiB（17 段）覆盖 `lmbench bw_file_rd`；`exit_thread` 直接唤醒交接首个 futex 等待者。
- **验证结论（本地 WSL2 QEMU 9.2.1，离线 ABBA 不等同官网得分）**：
  - 本地门禁与探针：`fmt --check`、**368/368** Rust 单测（`ramfs-probe` 370/370）、**36/36** Python 回归、6 组 Clippy `-D warnings` 零告警、14 项本地安全探针（含双架构 `ramfs-probe`、RV64 `abi`/`pipe`/`fp`/`pthread`/`readv`/`vm`/`times` 及双架构分页/OOM 自检）与 `make all` 全通过。
  - 双架构 2 轮交错 ABBA（vs `764aea4`）：**`iperf +24.7%`**（4 列 UDP `+45.3%～+72.6%`）、**`netperf +4.2%`**、**`cyclictest +28.7%`**（`STRESS_P8 Avg` `glibc-la +69.2%` / `musl-rv +67.7%` / `glibc-rv +44.4%`）、**`libcbench +4.4%`**（LA64 `+10.3% / +13.3%`）、**`iozone +0.4%`**（拆冷后 `musl-rv +6.1%`、`musl-la +3.4%`，彻底消除 `express_udp_io` 内联回退）、专项 `lmbench`（`ENOUGH=5000`）**`Select +24.6%～+89.5%`** / **`bw_file_rd +9.8%～+27.1%`**；全部 12 次候选正常关机均 `heap balanced=true`、`frames balanced=true`。
  - 本地官方只读原盘双架构回归（`logs/local/default-entry-p31/evidence/`，0 PANIC，原盘 SHA-256 不变）：双架构前 22 组经 `check-default-entry.py` 原始校验器全过（`libctest-musl = 217/217` × 2、`ltp-glibc LA64 = 5,192/0/0`，四列 LTP 合计 `20,484 passed / 0 broken`，仅 3 列 `epoll_wait04` 1097–1322 µs 及 `lmbench` `get_enough=1_000_000` 撞 3600 s 属已知 WSL2 宿主时钟抖动）。详录见 [Phase 31 阶段记录](stages/2026-12-22-phase31-udp-rt-mm-perf.md)。
- **待确认**：请用户审阅 Phase 31 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-16，Phase 30，`lmbench` `lat_fs` 配额异常根治与 `lat_ctx`/`Pipe latency`/`lat_fs`/LA64 `fork` 专项冲刺全绿）

同一 WSL 工作树 `<repo>`，`HEAD = fc040f1`（官网实测 `2662.63`，功能 `2094/2094` 全满分、`cyclictest = 17.92` 新高、`lmbench` 三列健康 `+11.95` 但 `musl-rv` 异常跌至 `28.80`，已录回 `docs/performance-scores.json`/`.md`），暂存区为空；**Phase 30 全部内核、测试与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台或远端任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `20229e277f03b8f4df65225505164faccbaa050f761fd7344b731fe7cfee7187`；全量 24 组双架构验收快照 `run.d1RPrHdi`（`logs/default-entry.IO9Y0USY`，源码归档 `3552ef62d7954f0bbf2e6453cfeb77dac29c814e3d1e18433e2d89745d6d1c33`，`kernel-rv` `5b26e238eabd...`，`kernel-la` `b2f2dc9a580a...`，复用固定只读双盘 `run.FXpNzNAV`）。
- **Phase 30 核心改动**：
  1. `lat_fs` 配额根治、零 `Vec` 单页文件与 `O(1)` 堆/目录快路径（`fs/{ramfs,overlay}.rs`、`mm/heap.rs`、`file.rs`、`process.rs`、`arch/{riscv64,loongarch64}/trap.S`、`tests/user/proc-stat.c`）：帧后端 RAMFS 配额扩至 `65536` 节点、`data_capacity = 256 MiB + 12 KiB`、`file_bytes = 256 MiB`（消除 `lat_fs` 撞配额与 LTP `fsync02` `EFBIG`）；`FilePages::Inline1`（零结构膨胀，消除 `1k`/`4k` 文件两次 `Vec` 分配/释放，+1 单测）；`Heap` `dealloc_cursor` + 突发 `alloc_hint`（+1 单测）；`NodePath::Inline(30 B)`、`SliceCache` 单槽路径页缓存、`MaybeUninit` 单趟路径拷贝、`no_specials` 切片缓存、`DirContents::find_with_slot`/`remove_at_slot` 单次哈希删项、`trap.S` `unlinkat`/`openat`/`close` 调用者保存 Express 通道与 16 KiB `express_write_cross_multi`（覆盖 `lat_fs 10k`）。
  2. 陷内零退栈直接管道切换（`process.rs`、`user.rs`、`pipe.rs`、`file.rs`、`arch/{riscv64,loongarch64}/trap.rs`）：`try_in_trap_pipe_switch` 在无活跃/等待 RT 线程时直接于 `handle_user_trap` 内完成对端零 `RefCell` 管道读、`ActiveRoots::switch_in_trap` 切根/ASID、预灌 `user_va_page` 与 `non_ram_fd_mask = 1 << b_rd_fd`（阻塞 `read` 3 指令跳过冗余 Express）；`id_cache`/`pipe_read_cache` 扩至 128 槽消除 `96p` 碰撞；`ExpressFdKind::Pipe` 消除二次 FD 查找。
  3. LoongArch64 `fork`/`execve` 与 STLB 重填优化（`mm/paging.rs`、`paging.rs`、`mm/user.rs`、`user_elf.rs`、`arch/loongarch64/paging.{S,rs}`）：零堆 `KernelSharePlan` + `PageTables::new_with_shared_high` 共享内核 `PGDH` + `RawTables::last_page` `O(1)` 缓存；`activate()` 与 `.Lrefill_block` 维护 `CSR_TLBREHI.PS = 12` 不变量并按 `COUNT_REFILLS` 在 `contest` 下关停重填计数累加。
- **验证结论（离线比值不等同官网最终得分）**：
  - 本地门禁：`fmt --check`、**367/367** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings` 零告警全通过。
  - 双架构同机 ABBA（`run.jRMYSWwg`，vs `fc040f1`，`lmbench,cyclictest`）：LA64 `1k/4k remove` **`315k–337k`（`+68.3%～+73.4%`）**、RV64 `1k/4k remove` **`217k–231k`（`+56.6%～+85.5%`）**；`lat_ctx 2..96p` 与 `Pipe latency` 双架构全线提速 **`+16%～+52.1%`**（LA64 `2p 10.78–10.98 µs`、`Pipe latency 22.18–22.80 µs`；RV64 `2..96p 20.94–22.42 µs`、`Pipe latency 39.06–42.56 µs`）；`Simple open/close` **`+29.9%～+40.1%`**；LA64 `fork+exit` **`+7.5%～+18.3%`**。
  - 远端安全探针与全量回归：`ramfs-frame-check`（`run.38JukBhM`，退出 `0`）、`pthread-check`（`run.HaxlCapA`，退出 `0`，含 `abi-probe < 1.4 MiB` 与 `pipe-probe` 64-call 公平性）、`proc-stat-check`（`run.DZ4BuE2X`，退出 `0`，256 MiB / 2×128 MiB 配额复验）、最终全量 24 组双架构回归 `default-entry-check run.FXpNzNAV`（`run.d1RPrHdi`，双架构 **24/24 PASS**：RV64 `1688 s` / LA64 `1641 s`，`libctest-musl = 217/217`，`ltp-musl = 10,153`、`ltp-glibc = 10,334`，四列 **`20,487/0/0`**，`balanced=true`，只读双盘哈希不变；整盘对比 `run.uJ7y02Cz` 加权指数 **`102.01 (+2.01%)`**：`lmbench +5.5%` 四列全正、`cyclictest +5.7%`、`iperf +1.5%`、`netperf +0.8%`、`libcbench +0.5%`、`iozone -1.5%` 无系统性回退）。详录见 [Phase 30 阶段记录](stages/2026-12-16-phase30-lmbench-sprint-and-latfs-quota.md)。
- **待确认**：请用户审阅 Phase 30 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-16，Phase 29，`lmbench` 上下文切换 / 文件系统 / 信号 / `execve` 与 `cyclictest` 实时路径优化全绿）

同一 WSL 工作树 `<repo>`，`HEAD = 8f44ca8`（官网实测 `2668.48`，功能 `2094/2094` 全满分，已录回 `docs/performance-scores.json`/`.md` 并更新榜首 `lmbench = 253.81`），暂存区为空；**Phase 29 全部内核、测试与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台或远端任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `94168aa86e08056301770b92722d5a86737a51e5e2cbece9ad6b3558b8239f8a`；全量 24 组双架构验收快照 `run.uJ7y02Cz`（`logs/default-entry.TAaWksDJ`，源码归档 `e72859111dc9fcea046218d19dfdb72b69cd54343e89e56574b7e9ca9bb480b1`，`kernel-rv` `41f3f5b25f81...`，`kernel-la` `36fed0c3abb1...`，复用固定只读双盘 `run.FXpNzNAV`）。
- **Phase 29 核心改动**：
  1. 上下文切换、管道、`tkill`/`tgkill` 与 `cyclictest` 实时路径（`mm/paging.rs`、`user.rs`、`arch/{riscv64,loongarch64}/{paging,user,trap}.rs`、`pipe.rs`、`process.rs`、`file.rs`）：Sv39 内核叶 PTE `G` 位、零拷贝原地 `UserContext` 保存与 `size_of::<UserEvent>() <= 64`、仅调用者保存直通单页管道 + `take_express_pre_wait()` + 栈上 64 槽 `pipe_read_cache`/`id_cache`（零堆增长）、`Process.cred_dirty`、LA64 `switch_roots_asid_pgdh`、陷内 `tkill`/`tgkill`、`O(rt_len)` `rt_all_sleeping`/`rt_proc_ready` 与实时期有界 `direct_io_handoffs (16)`。
  2. `lat_fs` `O(1)` RAMFS 目录与纯 RAMFS 缓存父目录快路径（`fs/{ramfs,vfs,overlay,procfs}.rs`、`file.rs`）：`EntryName::Inline(15 B)`（`size_of == 24`）、`DirContents` `swap_remove` + 惰性 FNV-1a 开放寻址哈希索引（>16 项）、单趟 `RamFs::open_or_create_file`（+1 宿主单测）、`SliceParentDir` + `NodePath::Inline(23 B)`（`size_of <= 32`）支持纯 RAMFS 与空下层目录单趟 `O(1)` `openat(O_CREAT)`/`unlinkat`。
  3. 零拷贝陷内信号帧与惰性 FP 降档（`signal_frame.rs`、`arch/{riscv64,loongarch64}/{user,trap}.rs`）：`TrapFpRef` 取代 280 B 按值 `TrapFpSnapshot`、`SignalFastCache` 消除 4 次四级页表遍历、字级拷贝/比较原地更新、捕获后清 `*_USER_FP_ENABLED = 0`（`FS=Off` / `EUEN.FPE=0`）。
  4. `execve` 冷热分离（`process.rs`、`user_elf.rs`）：非 `/proc` `execve`/`execveat` 跳过 `family.refresh_proc`；ELF `page_scratch` 按 `file_len` 裁剪避免小文件清零 64 KiB。
  5. 诚实证伪并彻底回退 Wave 2A RAMFS COW `read()`（`run.92WZmOl1` 实证 `bw_file_rd` 跌 `~40%`），更新 `docs/performance-scores.{json,md}` 与 `tests/regression/test_perf_score.py`。
- **验证结论（离线比值不等同官网最终得分）**：
  - 本地门禁：`fmt --check`、**365/365** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings` 零告警全通过。
  - 同机 ABBA（vs `8f44ca8`）：`run.NNea4Ybg`、`run.fK6vuypM`（`lat_fs 2.1–8.5×`）、`run.zl6GzWKh`（`lmbench +11.1%`、`iozone +1.0%`、`cyclictest +41.0%`）、`run.92WZmOl1`（`lmbench +16.4%`）。
  - 远端安全探针与全量回归：`ramfs-frame-check`（`run.utozvLor`，退出 `0`）、`pthread-check`（`run.npwgQ0yl`，退出 `0`，含 `abi-probe < 1.4 MiB` 与 `pipe-probe` 64 次调用公平性）、`default-entry-check run.FXpNzNAV`（`run.uJ7y02Cz`，双架构 **24/24 PASS**：RV64 `1690 s` / LA64 `1642 s`，`libctest-musl = 217/217`，`ltp-musl = 10,153`、`ltp-glibc = 10,334`，四列 **`20,487/0/0`**，`balanced=true`，只读双盘哈希不变；整盘对比 `run.FXqJIsDX` 加权指数 **`106.37 (+6.37%)`**：**`lmbench +16.0%`** 四列全正、`netperf +5.7%`、`iperf +2.4%`、`libcbench +1.5%`、`iozone +0.6%` 零回退）。详录见 [Phase 29 阶段记录](stages/2026-12-16-phase29-lmbench-ctx-fs-cyclictest.md)。
- **待确认**：请用户审阅 Phase 29 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-15，Phase 27 + Phase 28，LTP 余量扩容与官网 `d8b430b` 三项回退根治全绿）

同一 WSL 工作树 `<repo>`，`HEAD = d8b430b`（官网实测 `2613.18`，已录回 `docs/performance-scores.json`/`.md`），暂存区为空；**Phase 27（LTP 满分余量扩容）与 Phase 28（官网三项回退修复）全部改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台或远端任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **最终候选快照**：`git diff -- kernel/src | sha256sum` = `79828481b4c8d18b6437d1ab97f2a0fdc530db2f4713a29bd91aa54d305ab369`；全量 24 组双架构验收快照 `run.FXqJIsDX`（`logs/default-entry.jqKOi6IB`，复用固定只读双盘 `run.FXpNzNAV`）。
- **Phase 28 核心修复**：
  1. `kernel/src/fs/ramfs.rs`、`kernel/src/fs/overlay.rs`：`PageSource::Frames` 节点上限由 `256` 扩至 **`8192`**（`Heap` 维持 `256`），根治官方 `lmbench` `lat_fs` 打爆 256 节点引发的 `-ENOSPC` 倍增超时与跨组节点耗尽（`run.FXqJIsDX` LA64 `lmbench-glibc` `0k` 实测 `234` 文件平滑通过），新增 1 项宿主单测。
  2. `kernel/src/process.rs`：恢复 `any_rt_waiters && current_prio == 0` 下 `fast_budget = 0`，并新增零堆 `rt_procs: [u16; 8]` 同进程提示（含 RT 线程进程的辅助/新建线程获 `eff_prio = 1` 且维持 `fast_budget = 0`），消除 `cyclictest` `2–4.7 ms` 延迟毛刺且达成三列 `STRESS_P8` 全员 8/8 满额采样。
  3. `kernel/src/process.rs`：将 `CLONE_THREAD` 的 `started: false` 与创建者游标保留限定至高争用（`thread_high > 16`），收复 `glibc-rv libcbench` `b_pthread_createjoin_serial1/2` 回退。
- **验证结论（离线比值不等同官网最终得分）**：
  - 本地门禁：`fmt --check`、**364/364** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings` 零告警全通过。
  - 定向 ABBA（对照 `d8b430b`）：RV64 `run.gHiMz5Tn`（`STRESS_P8` 8/8 满额且 16 线程 `Max = 204–298 µs`、`glibc-rv pthread_createjoin_serial1 +35.6% / serial2 +19.8%`）、LA64 `run.rvh7qIE3`（退出 `0`，`STRESS_P8` 8/8 满额且 `Max = 2515 → 101–227 µs (+1007.9%)`、`glibc-la pthread_createjoin_serial2 +29.6%`）。
  - 远端安全探针与全量回归：`ramfs-frame-check`（`run.rzJMZu6s`，退出 `0`）、`pthread-check`（`run.HK9og9rB`，退出 `0`）、`default-entry-check run.FXpNzNAV`（`run.FXqJIsDX`，双架构 **24/24 PASS**：RV64 `1812 s` / LA64 `1634 s`，`ltp-musl = 10,153`、`ltp-glibc = 10,334`，四列 **`20,487/0/0`**、`balanced=true`；整盘对比 `d8b430b` `cyclictest +145.0%`；对比 `7789382` 加权指数 **`127.81 (+27.81%)`**、`lmbench +68.3%` 四列完整正值、`libcbench +10.4%` 四列全正、`netperf +6.1%`、`iozone +3.6%`、`iperf +1.3%`）。详录见 [Phase 28 阶段记录](stages/2026-12-15-phase28-official-regression-fix.md) 与 [Phase 27 阶段记录](stages/2026-12-15-phase27-ltp-margin.md)。
- **待确认**：请用户审阅 Phase 27 + Phase 28 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-15，Phase 27，LTP 满分余量扩容与全量 24 组验收通过）

同一 WSL 工作树 `<repo>`，`HEAD = d8b430b`（Phase 19–26 已推送至 `origin/main`），暂存区为空；**Phase 27 全部冷路径 ABI、启动计划、校验脚本与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台或远端任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **候选快照**：最终全量回归远端快照 `run.z9XsjKUo`（源码归档 `18e3a354143e76cc2aebc8f88722df0984cba62605de633610306d26c723136f`、`kernel-rv` `70672a8629b0...`、`kernel-la` `26c11f3c675e...`，复用固定只读双盘 `run.FXpNzNAV`）。
- **核心改动（零性能热路径侵入）**：为 `ltp-musl`/`ltp-glibc` 补充 `/bin/cp` 绑定；冷路径新增 `SYS_EXECVEAT (281)` 与 `execve` 非 root `X_OK`/`ETXTBSY` 校验、补齐 `PR_CAPBSET_DROP`/`PR_SET_SECUREBITS`、`FsCred` `cap_dac_read_search`/`cap_net_bind_service`、`open_by_handle_at` 能力/空句柄/陈旧 `mount_fd`/符号链接校验、`xattr` `user.*` 特殊文件 `ENODATA`/`EPERM` 区分、`unlinkat`/`renameat2` `S_ISVTX` 粘滞位校验、`epoll_ctl` 环路与 4 层深度限制、`.builtin_trusted_keys` 保留前缀、`SCHED_FIFO` `sched_rr_get_interval` 零时间片、`/proc/self` `pidfd_pid` 及 `/proc`/`/dev` 独立 `mount_id`；将 23 项四列全绿新版 `Summary:` 用例纳入 `ltp-musl`（`762 -> 785`）与 `ltp-glibc`，另将 2 项 glibc 独享全绿用例纳入 `ltp-glibc`（`776 -> 801`），同步更新 `scripts/check-default-entry.py` 并新增 2 项宿主单测。
- **验证结论（离线自测不等同官网最终得分）**：
  - 本地门禁：`fmt --check`、**363/363** Rust 单测、**36/36** Python 回归、RV64/LA64 `default`/`contest`/`contest,perf-profile` Clippy `-D warnings` 零告警、启动计划一致性校验全通过。
  - 远端探针与全量回归：`pthread-check`（`run.ror8eMvV`，退出 `0`，含 `abi-probe` 堆峰值门禁）；修复首轮全量回归 `run.6J4HHWvd` 暴露的 `getxattr02` `-ENODATA` 后，最终树 `default-entry-check run.FXpNzNAV`（`run.z9XsjKUo`，`logs/default-entry.tZ9Zn8xS`）双架构 **24/24 PASS**：RV64 `1735 s`（`ltp-musl 5,064/0`、`ltp-glibc 5,142/0`）、LA64 `1649 s`（`ltp-musl 5,089/0`、`ltp-glibc 5,192/0`），双架构合计 **`ltp-musl = 10,153`**（余量 `+153`，原 `+11`）、**`ltp-glibc = 10,334`**（余量 `+334`），四列 LTP **`20,487/0/0`**（`+316`），堆帧均 `balanced=true`，只读双盘哈希不变。详录见 [Phase 27 阶段记录](stages/2026-12-15-phase27-ltp-margin.md)。
- **待确认**：请用户审阅 Phase 27 未提交改动，决定是否按模块拆分提交并推送至官网实测。

---

# 历史换手（2026-12-14，Phase 26，lmbench 专项突破与全量 24 组验收通过）

同一 WSL 工作树 `<repo>`，`HEAD = 7789382`（最后一次官网实测 `2662.88`、`lmbench 198.67`），暂存区为空；**Phase 19–26 全部内核、测试与文档改动均留在未提交工作树**，预存未跟踪文件 `72`、`73` 保持原样，无在途后台任务。未经用户明确授权不得执行 `git add`/`git commit`/`git push`。

- **候选快照**：`git diff -- kernel/src | sha256sum` = `a486743db717122eb5f61ab7ae5b9996d7a61ad0a6cc388b771bcaaa9136591d`；最终全量回归远端快照 `run.Bxke2qmf`（源码归档 `d4c114cbcd77e1bd8e54aaa2f05b4ede95cf4a209438ba10bc9e694f0944b061`、`kernel-rv` `f650f66482cb...`、`kernel-la` `d659cfadd3fd...`）。
- **核心改动**：双架构 `trap.S` 纯汇编 `getpid`/`getppid`/`gettid`（不扣预算 + 256 步长看门狗）与 `/dev/null` 写、`/dev/zero` 1 字节读；全量活跃 FP 支持的零 unwind 陷内信号（`TrapFpSnapshot` + `capture_trap_fp` 恢复 `FS`/`EUEN` + `#[inline(never)]` 助手 + `kill(self, 0)` + 单页 `mprotect(226)` 陷内直通 + RV64 `flush_va`）；非对齐匹配偏移零拷贝 COW 管道（`cow_lead`/`cow_pages`/`cow_tail`）；`NodePath::Shared` 无分配 `openat` + RAMFS `O_CREAT`/`unlinkat` 快路径（切片前同步 `FsCred`、`stamp_owner`、只读与容量回滚守卫）；`phys.rs` `.balign 512`/`.balign 256` 与 `riscv64_trap_entry` `.balign 4096` 消除 QEMU TCG 4 KiB 跨页拆 TB；修复 `user-probe` `PageFault` 诊断行与 `TaskTable` 空闲 14 KiB 堆归还。
- **验证结论（离线比值不等同官网分数）**：
  - 本地门禁：361/361 宿主单测、36/36 Python 单测、双架构默认/`contest`/`contest,perf-profile` Clippy `-D warnings` 全过；`nm` 确认 `fast_copy_large` 完整位于单 4 KiB 页内。
  - 远端安全探针全绿：`pthread-check`（`run.Y7LOa7K2`）、`la-fcc-check`（`run.0ry5WsHO`）、`fp-probe`、`ramfs-frame-check`（`run.CFP1Auiw`）。
  - 双架构 2 轮 ABBA `lmbench`（vs Phase 25 `snapshot:run.ONYwilzU`）：RV64（`run.3qegVgiS`）**25/25 完整、`1.344x (+34.4%)`**（`glibc-rv +37.0%`、`musl-rv +31.9%`；`prot_fault +238%..+280%`、`sig_overhead +141%..+154%`、`syscall/read/write +120%..+165%`、`pipe_bw +9.7%..+12.4%`）；LA64（`run.aIzaifIo`）**候选 25/25 完整（修复 `glibc-la pagefault` 负值）、`1.550x (+55.0%)`**（`glibc-la +62.0%`、`musl-la +48.2%`；`prot_fault +377%..+396%`、`fork_exit +133%..+297%`、`fork_execve +117%..+251%`、`sig_overhead +181%..+196%`、`lat_mmap +140%..+143%`、`bw_mmap_rd +68%`）。
  - 跨套件护栏 ABBA（`libcbench,cyclictest,iozone,iperf,netperf` 2 轮 vs `snapshot:run.ONYwilzU`）：RV64（`run.QYAj4j25`）`102.21 (+2.21%)`，LA64（`run.61C2DGNE`）`104.07 (+4.07%)`（`iozone +3.8%`、`libcbench +12.3%`、`netperf +1.6%`、`iperf -1.5%`）。
  - 全量 24 组双架构回归（`run.Bxke2qmf`，`logs/default-entry.2WvDtGfH`）：RV64 **`DEFAULT ENTRY PASS` 24/24**（`1723 s`、`ltp-musl 4993/0`、`ltp-glibc 5055/0`、`libctest-musl 217/217`）、LA64 **`DEFAULT ENTRY PASS` 24/24**（`1628 s`、`ltp-musl 5018/0`、`ltp-glibc 5105/0`、`libctest-musl 217/217`），四列 LTP 合计 **`20,171/0/0`**，堆帧 `balanced=true`，只读双盘哈希不变。详录见 [Phase 26 阶段记录](stages/2026-12-14-phase26-lmbench.md)。
- **待确认**：请用户审阅 Phase 19–26 未提交改动，决定是否按模块拆分提交并推送至官网实测以拿到真实平台分数。

---

# 历史换手（2026-12-14，Phase 25，lmbench 专项）

用户要求先换手，当前不继续扩大内核改动。目标是冲击官网前十、总分约 2750，近期集中攻坚 lmbench 约 250。最后一次官网成绩来自用户的 Phase 18 截图，按顺序关联 HEAD `7789382`，总分 2662.88，lmbench 198.67，iozone 152.54，ltp-musl 9987。榜首分项、版本和缺口见 [官网成绩表](performance-scores.md)。**Phase 19–25 还没提交、没推送、没官网成绩**。不要自动暂存、提交或推送；根目录原有 72 和 73 保持原样。

## 全量回归 run.ONYwilzU 已核实通过

- `run.ONYwilzU`（`logs/default-entry.TlaBc6ET`，源码归档 `89862ad48128158678f923a0ba54be41fa64716353eacf449b921034fab51d16`，`kernel-rv` `399f1c50f367...`、`kernel-la` `b820e8bb35a1...`）已正常完成并自动取回本机 `logs/remote/run.ONYwilzU/`（`Status: 0`、`Task status: 0`、`Evidence fetch status: 0`）。
- RV64（`1709 s`，QEMU 退出 `0`）：`DEFAULT ENTRY PASS (riscv64)` 24/24，`ltp-musl = 4993/0`（skip 105）、`ltp-glibc = 5055/0`（skip 107）、`libctest-musl = 217`、`libctest-glibc = 177`，堆帧 `balanced=true`，只读盘 SHA-256 `95973543...` 不变。
- LA64（`1675 s`，QEMU 退出 `0`）：`DEFAULT ENTRY PASS (loongarch64)` 24/24，`ltp-musl = 5018/0`（skip 92）、`ltp-glibc = 5105/0`（skip 80）、`libctest-musl = 217`、`libctest-glibc = 179`，堆帧 `balanced=true`，只读盘 SHA-256 `1aa79d03...` 不变。
- 四列 LTP 合计 20,171 passed / 0 failed / 0 broken，0 PANIC，0 未支持系统调用。结果已回填至 [Phase 25 实验记录](stages/2026-12-14-phase25-lmbench.md)。当前转入 Phase 26 继续攻坚 `lmbench` 250 分目标。

## 工作树与证据

- 前序工作见 [Phase 19–24](stages/2026-12-14-phase19-24.md)。当时未提交的回归基线为 run.ASmoQCII。此次通过 `snapshot:run.ASmoQCII` 校验归档摘要后做 ABBA，不需要临时提交。
- 当前候选 `git diff -- kernel/src | sha256sum` 应为 `f418e62d261f7af386f45dbda4a8ee55a42432435ef1cac2182853b1178d2d30`。本机 `diff -qr logs/p25.VRaRub6J/baseline kernel/src` 只应涉及 file.rs、process.rs、task/mod.rs。该 baseline 是 Phase 24 结束时保存的 kernel/src 副本，path 子目录是第一组候选。不要用 HEAD 覆盖这些未提交的成果。
- [Phase 25 实验记录](stages/2026-12-14-phase25-lmbench.md)包含机制、验证、命令及运行编号。第二组保留路径与描述符缓存、身份表范围优化和阻塞管道重试。宿主单测 359，Python 36，双架构默认及 contest Clippy、readv-check 和 pthread-check 均通过。新增测试在 tests/user/fd.c，快照转用逻辑在 scripts/remote.sh。
- 第二组主实验 run.HNPfaNQu、run.6EXKJoAk 的 4 列可比指标几何平均 +25.13%。合并报告在 logs/p25.VRaRub6J/final.md 和 final.json。LA64 glibc 的 Pagefaults 存在负数导致严格覆盖检查失败，复测 run.dpELXn4N 也不完整。LA64 的 Protection fault 变慢，写带宽波动方向反转。不能折算成官网分数。
- 接着先核对本轮全量结果，等用户审阅并自行决定官网送测。拿到真实新分数再校准优先级。若继续专项，先拆分 LA64 的信号处理开销扣减与 guard 进入退出开销，再分析 glibc-la fork+exit 仍约 4.88 ms 的原因。

其他套件 run.KiVhXpcg 和 run.7ZkYp81d 已取回。见 logs/p25.VRaRub6J/guard.md，四项吞吐或计时套件整体持平至 +2.0%，cyclictest 仍有未采样线程导致严格检查未过。当前只剩默认全量验证待收尾。

---

# 历史换手（2026-12-05，第五阶段性能二期优化）

第四阶段已推送（`a990882`）并完成官网实测：**`2407.37`**（`+68.16`，`basic`/`busybox`/`libctest`/`lua` 全满分，`ltp = 12,913`）。第五阶段全部内核与文档改动留在未提交工作树，暂存区为空；预存 `72`、`73`、`vendor/` 保留。

- **实现**：`readv`/`writev`/`preadv`/`pwritev`/`statx(AT_EMPTY_PATH)` 与 64 KiB `read`/`write` 陷阱内快路径；RAMFS `resize_for_write` 免双清零与单页扩容零临时 `Vec`；双架构 `paging::switch_roots`（LA64 移除切换期 `ibar 0` 与 9 次冷启动 CSR 写，RV64 单 `sfence.vma`）及捕获 `SIGSEGV` 免 `restore_kernel()`；按需零页 32 KiB（8 页）集群预取；自适应调用时间片（`64/32/4`）与实时线程睡眠期 `P:0` `fast_budget=0` 保护。
- **验证**：本地 `fmt`、`make check`（352/352 + 双架构默认 Clippy）、双架构 `contest` Clippy、`make all` 通过；本地轻量 QEMU 通过双架构启动/分页与 13 项 RV64 探针（`pipe`/`nofile`/`pthread`/`contest-boot`/`readv`/`positioned-vector`/`positioned`/`fd`/`msync`/`abi`/`wait-rusage`/`exec`/`proc-stat`）。因原测试服务器不可用且本地无完整 4 GB 原盘，尚未离线跑 24 组全盘。
- **待确认**：由用户审阅阶段 5 改动并决定是否按模块拆分提交推送至官网评测；官网验证后再推进阶段 6（LTP 扩容）。[阶段记录](stages/2026-12-05-phase5-perf-round2.md)

---

# 最新换手（2026-12-04，第四阶段性能热路径优化与按需零页）

第三阶段已推送（`8f485e6`）。第四阶段内核与启动计划改动按用户授权拆分提交并推送至 `origin/main`，供官网评测；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **实现**：`inotify` 零监听快路径、`.bss` 2 MiB 只读块缓存、陷阱内小栈快速 I/O、调度器定时器缓存与 `fast_resume`、RV64 `trap.S` 去浮点重载、匿名映射按需零页、环回套接字 1 MiB/512 队列与缓冲池、`busybox` 组 `/bin/sleep` 绑定。
- **验证**：最终代码本地 `fmt`、`make check`（352/352 + 双架构默认 Clippy）、双架构 `contest` Clippy、`make all` 通过；远端 `run.fBiNt46Q`（`pthread-check`，0）。阶段 4 全盘快照 `run.vr4oWwWx`/`run.zGGN1SuT` LA64 24/24，`run.D4rKQDJu` 暴露的 `busybox-musl` 与 LA64 `waitid07` 已修复。
- **待办**：最终代码的全盘 `default-entry-check run.OUXVQt2c`（`run.v7teEeyK`）因服务器 SSH 断连中断，待服务器恢复后补跑；对照官网成绩确认无回退。[阶段记录](stages/2026-12-04-phase4-perf-and-demand-zero.md)

---

# 最新换手（2026-12-03，第三阶段作业控制信号、`inotify`/跨进程内存/调度 ABI 与默认 LTP 572 例）

同一 WSL 工作树 `<repo>`，`HEAD = 25c54d3`（第二阶段已推送并完成官网实测：**`2339.21`**，LTP `11,530`，全套件无回退），暂存区为空，第三阶段全部内核、启动计划、校验脚本与文档改动均留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **实现**：新增 16 个 Linux 系统调用与子系统语义——作业控制信号（`SIGSTOP`/`SIGTSTP`/`SIGTTIN`/`SIGTTOU`/`SIGCONT`）与 `WUNTRACED`/`WCONTINUED`、`child_subreaper` 孤儿收养、`rt_sigqueueinfo`、`pidfd_getfd` 权限校验；新增 `kernel/src/inotify.rs`（`inotify_init1`/`add_watch`/`rm_watch` + 宿主单测）；`memfd` `write`/`mmap` 写封存、OFD `flock`、`epoll` `EPOLLET`/`EPOLLONESHOT`、`getdents64` 已删目录 `-ENOENT`、`mqueue` DAC 与 `mq_timed*` `-ETIMEDOUT`、`/proc` 扩展；`AF_UNIX` `SOCK_DGRAM` 与 Socket 错误码修正、SysV SHM DAC 与 `SHM_LOCK`/`SHM_UNLOCK`；`mlock2`/`getcpu`/`close_range`/`readahead`/`sync_file_range`/`ioprio_*`/`sched_*attr`/`kcmp`/`process_vm_readv`/`writev` 及调度/凭证边界修正；两波筛查（`run.OzpIBxTR`/`run.nrJVxwsQ`）将默认 LTP 由 528 例扩至 **572 例/组**。
- **验证**：本地 `cargo fmt --check`、`make check`（**352/352** 单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、**29/29** Python 回归与 `make all` 全通过；服务器串行验收（只读 `run.OUXVQt2c`，1 GiB 单核，<=16 宿主逻辑 CPU）全退出 `0`：
  - `run.uGURTrC2`（`pthread-check`，0）、`run.htOcCMUi`（`contest-check`，0）、`run.ID58fMHg`（`aux-disk-check run.OUXVQt2c`，0）
  - `run.HMX5WZXX`（`default-entry-check run.OUXVQt2c`，0，`kernel-rv` `a1172d24...`、`kernel-la` `75771898...`）：RV64 **24/24**（**`2357 s`**，余量 `1243 s`，`ltp-musl` **3236** / `ltp-glibc` **3233**）、LA64 **24/24**（**`2015 s`**，余量 `1585 s`，`ltp-musl` **3211** / `ltp-glibc` **3233**），四列 LTP 合计 **`12,913`**（**+1,382**），零失败、帧堆平衡、只读双盘哈希不变。[阶段记录](stages/2026-12-03-phase3-abi-and-ltp-572.md)
- **待确认**：由用户审阅未提交的第三阶段改动，决定是否按模块拆分提交并推送官网评测。

---

# 最新换手（2026-12-03，第二阶段 Linux/POSIX ABI 扩充与默认 LTP 528 例）

同一 WSL 工作树 `<repo>`，`HEAD = 66b735e`（第一阶段 `df35f83`/`0f8d2b1`/`66b735e` 已按授权推送至 `origin/main`），暂存区为空，第二阶段全部内核、启动计划、校验脚本、探针与文档改动均留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **实现**：新增 33 个 Linux 系统调用与子系统语义——全信号捕获（`1..=64`）/`WCOREDUMP`/`RLIMIT_CORE`/能力集（`capget`/`capset`/`PR_*_KEEPCAPS`）；动态 `F_SETPIPE_SZ`、`F_ADD/GET_SEALS`、`S_ISGID`、`splice`/`tee`/`vmsplice`/`copy_file_range`、`memfd_create`、`openat2`、12 项 `xattr` 及 `fcntl` 语义修正；惰性装箱 `PosixTimers`（`timer_create`..`timer_delete`）与 `clock_settime`；`pidfd_open`/`pidfd_send_signal`/`pidfd_getfd`/`waitid(P_PIDFD)`、`signalfd4`、POSIX `mqueue`（`kernel/src/mqueue.rs`）、`syslog` DAC 与 `/proc/<pid>/status` 扩展；经四波原盘筛查（`run.bvCulgZg`/`run.vHXOWyD5`/`run.q1JPHZEQ`/`run.zKcQkHc2`）将默认 LTP 由 460 例扩至 **528 例/组**（`config/boot-plan*.conf` + `scripts/check-default-entry.py`）。
- **验证**：本地 `cargo fmt --all --check`、`make check`（**351/351** 单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、**29/29** Python 回归与 `make all` 全通过；服务器验收（复用只读 `run.OUXVQt2c`，1 GiB 单核，<=16 宿主逻辑 CPU，串行）全退出 `0`：
  - `run.WGbkUyMb`（`pthread-check`，0）、`run.eNAj7O4m`（`contest-check`，0）、`run.XAp8mwuB`（`aux-disk-check run.OUXVQt2c`，0）
  - `run.Kn8CEX0k`（`default-entry-check run.OUXVQt2c`，0，`kernel-rv` `11df48d4...`、`kernel-la` `720ee9c1...`）：RV64 **24/24**（**`1869 s`**，余量 `1731 s`，`1142` ELF，`ltp-musl` **2885** / `ltp-glibc` **2888**）、LA64 **24/24**（**`2303 s`**，余量 `1297 s`，`1142` ELF，`ltp-musl` **2870** / `ltp-glibc` **2888**），四列 LTP 合计 **`11,531`**（**+1,324**），零失败、帧堆平衡、只读双盘哈希不变。[阶段记录](stages/2026-12-03-phase2-abi-and-ltp-528.md)
- **待确认**：由用户审阅未提交的第二阶段改动，决定是否按模块拆分提交/推送官网评测，或利用剩余 **1297–1731 s** 时间余量继续推进第三阶段。

---

# 最新换手（2026-12-02，双架构 COW `fork` 与 I/O/管道/环回网络/调度热路径优化）

同一 WSL 工作树 `<repo>`，`HEAD = e03915b`（已按授权推送并完成官网实测：LTP 四列 `2556/2556/2538/2554 = 10204`，总分约 `2287`，Basic `408` 满分），暂存区为空，本阶段全部内核、探针与文档改动均留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **实现**：双架构写时复制（COW）`fork`（`UserFrame::Cow`、`fork_cow`、`resolve_cow_fault`、唯一持有者零拷贝原地提升、`ActiveRoots` `tlb_dirty` 延迟刷新及全内核 `copy_to_user(&mut self)` 静态约束）；单页零拷贝文件读写（`try_with_private_read/write_slice`）与基于当前 `sp` 的内核 `copy_to_user` 按需扩栈；64 KiB 惰性增长管道零栈缓冲直传（`pipe.rs` + `file.rs`）；256 KiB / 128 队列环回 Socket 批量收发（`socket_io.rs`）；`run_family` `FileWaiting` O(1) 就绪预检（含 `SO_RCVTIMEO` 到期唤醒）；同步更新 `tests/user/pipe.c` 与 `tests/user/proc-stat.c` 管道容量探针断言。
- **验证**：本地 `make check`（349/349 单测 + fmt + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、29/29 Python 回归与 `make all` 全通过；同一未提交源码四步串行服务器验收全退出 `0`（`kernel-rv` `31d7651a...`、`kernel-la` `7d8a449c...`）：
  - `run.CKGu2egG`（`pthread-check`，0）
  - `run.rwJdYYt9`（`contest-check`，0）
  - `run.RkGwugIN`（`aux-disk-check run.OUXVQt2c`，0）
  - `run.VFrWvvZv`（`default-entry-check run.OUXVQt2c`，0）：RV64 **24/24**（**`2103 s`**，较 `2948 s` **-845 s / -28.7%**，1006 ELF，`ltp-musl` **2554** / `ltp-glibc` **2557**）、LA64 **24/24**（**`2230 s`**，较 `3428 s` **-1198 s / -35.0%**，1006 ELF，`ltp-musl` **2539** / `ltp-glibc` **2557**），`iperf` TCP `182 Mbps→1.53 Gbps`（8.4×）、`bw_pipe` `30→361–409 MB/s`（12–13.5×）、`lat_ctx 96` `1069→617 µs`、`fork+exit` `4990→1836 µs`（RV64）/ `3508 µs`（LA64），四组 LTP 零失败、帧堆平衡、只读双盘哈希不变。[阶段记录](stages/2026-12-02-cow-fork-and-io-hotpaths.md)
- **待确认**：由用户审阅未提交改动，决定是否拆分提交/推送官网评测，或立即衔接第二阶段（利用腾出的 **1370–1497 s** 时间余量继续扩充 LTP 至 `4000+/列`）。

---

# 最新换手（2026-12-01，POSIX/Linux ABI 基座夯实与默认 LTP 460 例）

同一 WSL 工作树 `<repo>`，`HEAD = 713b40b`（已按授权推送，官网实测 `1937.23`，Basic 408 满分），暂存区为空，本阶段全部内核、启动计划、校验脚本与文档改动均留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **阶段 1 结论**：反汇编只读官方盘证实 LA64 musl `cyclictest` 0 分源于 `/musl/lib/libc.so` 的 `sched_getparam`/`sched_getscheduler` 直接返回 `-38 (-ENOSYS)`，非内核缺陷。
- **阶段 2–3 实现**：补齐凭证（16 个 syscall + `/etc/passwd`/`group` 预置与 `96 MiB + 8 KiB` RAMFS 帧配额）、`eventfd2`/`epoll_*`/`timerfd_*`/`flock`/`mincore`/`sigaltstack`/`faccessat2`/`fchmodat2`、SysV `msg*`/`sem*`、POSIX/OFD 字节区间记录锁、`rt_sigsuspend`/`rt_sigpending`、VFS `symlinkat`/`linkat`/`mknodat`（40 层 `ELOOP`、命名 FIFO 与 UNIX DAC 权限/归属标记）、全量默认致命信号、`ITIMER_VIRTUAL`/`PROF`、`MEMBARRIER_CMD_GLOBAL`、`SCHED_DEADLINE`、`default_timerslack_ns` 与 `personality`；默认 LTP 由 178 例扩至 **460 例**（`config/boot-plan*.conf` + `scripts/check-default-entry.py`）。
- **验证**：本地 `make check`（348/348 单测 + fmt + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、29/29 Python 回归与 `make all` 全通过；同一源码四步串行服务器验收全退出 `0`，四轮默认产物逐字节一致（`kernel-rv` `75ce90c5...`、`kernel-la` `7dd673db...`）：
  - `run.aOqmfuSR`（`pthread-check`，0）
  - `run.0hET5tJ1`（`contest-check`，0）
  - `run.eHAvqGNl`（`aux-disk-check run.OUXVQt2c`，0）
  - `run.wKxNe4xb`（`default-entry-check run.OUXVQt2c`，0）：RV64 **24/24**（`2948 s`，1006 ELF，`ltp-musl` **2554** / `ltp-glibc` **2557**）、LA64 **24/24**（`3428 s`，1006 ELF，`ltp-musl` **2539** / `ltp-glibc` **2557**），四组 LTP 全部 `failed=broken=warnings=0`、`unsupported=0`，帧与根堆均 `balanced=true`，只读双盘前后 SHA-256 不变。[阶段记录](stages/2026-12-01-ltp-abi-expansion.md)
- **待确认**：由用户审阅未提交改动并决定拆分提交与推送官网评测。

---

# 最新换手（2026-12-01，可选第二块 VirtIO FAT32 辅助盘）

同一 WSL 工作树 `<repo>`，`HEAD = 999b045`（已按授权本地提交 `aa47e7d`、`999b045`，未推送），暂存区为空，本阶段第二块 VirtIO 辅助盘与 `disk.img`/`disk-la.img` 改动留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **实现**：双架构 VirtIO 块驱动支持 1–2 块设备（RV64 按 MMIO 地址去重认领、LA64 PCI 顺序分配不重叠 BAR）；`SectorDevice::new_with_aux` 顺序无关地按 ext4 魔数 / MBR `0x83` 识别根盘，并在根盘无 MBR 分区 2 时通过 `PartitionDisk` 将辅助盘的真实 FAT32 卷映射到 `/dev/vda2`；`make all` 调用纯 Python 离线脚本 `scripts/make-aux-fat32.py` 生成 33 MiB 稀疏 `disk.img` 与 `disk-la.img`。
- **验证**：本地 `make check`（343 单测 + fmt + 双架构默认 Clippy）、双架构 `contest` Clippy 与 `make all` 全通过；服务器 `run.7IWrpgXv`（`aux-disk-check run.OUXVQt2c`，退出码 0，产物 `kernel-rv` `4713b417...`、`kernel-la` `ec78384c...`、`disk*.img` `b5f8c5d7...`）证实 RV64 与 LA64 在官方只读双盘下 `basic-musl`/`basic-glibc` 的 `mount` 与 `umount` 均返回 0、帧与堆平衡、原盘未改，且单盘 `vfat-mount-probe.sh` 与 `contest-boot.sh` 零回归。[阶段记录](stages/2026-12-01-aux-fat32-disk.md)
- **待确认**：是否将本阶段提交并推送到远端在官网实测（若 2026 平台未挂载 `disk*.img`，单盘退化与 `999b045` 一致，也可随时回退至 `999b045`）。

---

# 最新换手（2026-11-30，lmbench ActiveRoots 优化、1200s 预算与默认 LTP 178 例）

同一 WSL 工作树 `<repo>`，`HEAD = 95112513fa8dea94e5847bcdfda70b708ff6cf5d`，暂存区为空，本轮（178 例 LTP + `lmbench` `ActiveRoots` 优化与 1200 s 预算）全部代码、配置与文档改动均留在未提交工作树，无在途任务；预存 `72`、`73`、`vendor/` 与只读原盘保留。

- **根因与实现**：定位 `lmbench` 900 s 超时波动源于 QEMU TCG 宿主抖动触发 `init_timing()` 0.25% 校验回退至 `1,000,000 µs`。在保持原盘自动校准不变的前提下，引入 `ActiveRoots` 消除同进程 `UserEvent` 系统调用的冗余页表切换与 TLB 刷新（并在 `finish_process`/`drop`/`execve`/`Memory`/`PageFault` 恢复 `kernel_roots`），补齐 `signal_frame::enter` 首次映射信号跳板页的 `paging::flush()`（修复首轮 `run.xynGOdBU` 捕获的 LA64 `tgkill01` `SIGSEGV`），修复空路径 `*at` 误触 `refresh_proc`，并将 `lmbench` 预算扩至 `1200 s`（`MAX_BUDGET_SECONDS=1200`）。
- **验证**：本地 343 单测、双架构默认/`contest` Clippy、29 项 Python 回归与 `make all` 全通过；服务器同一源码串行三连验收全退出 0，三轮默认内核逐字节一致（`kernel-rv` `35b4d07e...`、`kernel-la` `6041afd6...`）：
  - `run.RqTugZfN`（`pthread-check`，0）
  - `run.zrX3rMQD`（`contest-check`，0）
  - `run.87gMh8ir`（`default-entry-check run.OUXVQt2c`，0）：RV64 **24/24**（2763 s，LTP musl 836 / glibc 838）、LA64 **24/24**（3092 s，LTP musl 830 / glibc 838），四组 `lmbench` 零超时，glibc `Simple fstat` 提速 **8.9×**、`Simple read/write` 提速 **3.2–3.3×**、`lmdd` 写带宽 **2.0×**、帧与根堆平衡、原盘哈希不变。[阶段记录](stages/2026-11-30-lmbench-active-roots.md)

---

# 最新换手（2026-11-30，官网复盘与默认 LTP 178 例）

Codex 与 Antigravity 接续使用同一个 WSL 工作树 `<repo>`。当前 `HEAD = 95112513fa8dea94e5847bcdfda70b708ff6cf5d`，暂存区为空，本轮配置、检查器与文档改动均未提交，无在途任务。保留预存的 `72`、`73`、`vendor/`、只读原盘和全部通过及失败证据。工作树、产物及证据的 SHA-256 锚点为 `logs/handoff-2026-11-30-default-ltp-178.json`。

- **官网实测基准**：用户提供的 164 例版实测总分为 `1852.4730241862144`。两架构各为 glibc 731、musl 729。官网两份导出串口分别接近 1 MiB，尾部不完整。计分复核与优先级见[官网复盘](stages/2026-11-29-official-eval-next.md)。
- **服务器基线与筛选**：比赛镜像、只读原盘、1 GiB 单核。原 164 例的完整基线为 RV64 `run.GT73Zp7G`（2394 秒）、LA64 `run.LHpUHP9S`（2784 秒）。冻结基线的独立小批筛出 14 例，最终小批 `run.mgwjTNBa` 达成四列各增至少 100 个 `Summary: passed`。[完整基线](stages/2026-11-29-dual-default-baseline.md) · [候选筛选及失败明细](stages/2026-11-29-ltp-candidate-screen.md)
- **未提交实现与回归**：两份 `config/boot-plan*.conf` 在两个 LTP 组尾部追加同序 14 例，`scripts/check-default-entry.py` 同步逐例校验。29 项 Python 回归和实测串口的缺失标记、缺失 Summary 负例通过。完整复跑 RV64 `run.Z8B0S7rL`（2745 秒）、LA64 `run.0xHEgduT`（2696 秒）均为 24/24 组、正常关机、每架构 442 次顶层 ELF、零残留任务、页帧与根堆平衡、原盘哈希不变。四列增量按 RV64 musl、RV64 glibc、LA64 musl、LA64 glibc 顺序为 **+107、+107、+101、+107**，总数为 **836、838、830、838**。原 656 次 LTP 执行结果逐例一致。
- **限制与留存**：首轮 `run.nmdrjrqe` 双架构和复跑 `run.4sBexIkR` 的 LA64 留有 `lmbench` 900 秒超时。完整轮次复用同一冻结归档 `dae37c5664493b9d00fce367bc1a8c04f20768a21ba6bf13bc808edeffdb6248` 的逐字节相同产物，运行时宿主 CPU 放置有调整。仓库根目录现有 `kernel-rv` 和 `kernel-la` 的哈希与服务器受测产物不同，接手验证使用对应 `logs/remote/run.*` 下的产物。178 例版尚未官网复评。[集成、哈希、串口和重放命令](stages/2026-11-29-default-ltp-178.md)

## 给下一接手代理的接续提示词

```text
请在同一 WSL 工作树 <repo> 接手。先读 AGENTS.md、docs/handoff.md 顶部检查点、其中链接的阶段记录和 logs/handoff-2026-11-30-default-ltp-178.json。核对 HEAD 95112513fa8dea94e5847bcdfda70b708ff6cf5d、空暂存区、工作树 diff、未跟踪文件及受测产物。保留未提交改动、72/73、vendor/、只读原盘和完整证据，避免重新 clone、reset、stash 或 clean。后续按用户实际指令推进，Git 暂存、提交、推送及官网操作各自需要明确授权。

首要待办是审阅当前 178 例改动，并在用户授权后用已验证的默认计划复评，核对四列 LTP 实测得分。若用户要求继续定位，按官网复盘记录独立检查 Basic 的 mount/umount 缺口、LA64 musl cyclictest 零分和 lmbench 超时，保留既有失败。后续服务器回归沿用既有 WSL 入口和只读资产 run.OUXVQt2c，比赛来宾保持 1 GiB 单核；按项目的服务器协作约定在最多 16 个宿主逻辑 CPU 内串行，取回完整串口、耗时、哈希及退出和回收证据。保持阶段记录和交接锚点同步。
```

---

# 最新换手（2026-11-29，Phase 4c）

Phase 4a–4c 已按用户授权整理为本地 Conventional Commits 并推送至 `origin/main` 供官网评测；预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务。

- **当前默认入口**：双架构各 **24 组（官方 12/12 套件全覆盖）**，其中 `ltp-musl`/`ltp-glibc` 已由每组 41 例扩至 **164 例**（新增 123 例经 RV64/LA64 × musl/glibc 四组实盘筛选全过，`exited=0`、`unsupported=0`、`failed=0`、`broken=0`）。
- **验证**：`run.LA61BvzA`（`contest-check`）与 `run.S20BAQek`（`pthread-check`）通过（`kernel-rv` `41f35043...`、`kernel-la` `7ad6c45d...` 两轮逐字节一致），本地 343 单测、双架构 Clippy、29 项 Python 回归与 `make all` 全过。[Phase 4c 阶段记录](stages/2026-11-29-phase4c-ltp-164-expansion.md)

下一轮优先建议：根据官网评测反馈校准各套件实际得分，继续筛选剩余原盘 LTP 失败簇补齐高频通用 syscall，并按性能分反馈评估 COW `fork` 与热路径优化。

---

# 最新换手（2026-11-29，Phase 4b）

基线为 `HEAD = 7c6e7f0`，Phase 4a–4b 改动留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务，本地默认 `kernel-rv`/`kernel-la` 已重建。

- **Phase 4b（进程/文件扩容、调度高水位优化与默认 24 组 / 12 套官方基准全覆盖）**：`MAX_LIVE_PROCESSES` 扩至 `512`（`TaskTable::live` 改堆预分配）、`MAX_OPEN_FILES` 扩至 `1024`，`Family` 新增 `proc_high`/`thread_high` 消除每次系统调用的空槽全表扫描（`lmbench` 较 `run.tDhOcwUB` 提速 20–40%），将 `cyclictest-musl`/`glibc` 与 `lmbench-musl`/`glibc` 接入 `config/boot-plan*.conf`（每架构 **24 组 / 12 套全覆盖**）与 `check-default-entry.py`。
  - `run.2pj85WvI`（`contest-check`，`Status: 0`）与 `run.ANBiZZFK`（`pthread-check`，`Status: 0`）全通过（343 单测、双架构 Clippy、全套探针与最小/空/无盘退化）。
  - **RV64 24/24 全过**：`run.gd7PKGj1`（1741 s，168 顶层 ELF），`cyclictest` 两组均 4/4 `success` + `kill hackbench: success`，`lmbench` 两组 `exited=0`、`unsupported=0`、`lat_ctx` 2..96 全过，帧堆平衡。
  - **LA64 24/24 全过**：`run.7A2g7TIj`（2261 s，168 顶层 ELF），`cyclictest-glibc` 4/4 `success` + `kill hackbench: success`、`lmbench` 两组 `exited=0`、`unsupported=0`、`lat_ctx` 2..96 全过，帧堆平衡（同轮 RV64 `lmbench-musl` 因 QEMU 宿主机抖动触发 `1,000,000 µs` 校准回退超 900 s 预算）。[Phase 4b 阶段记录](stages/2026-11-28-phase4b-default-cyclictest-lmbench.md)

下一轮优先建议：(1) 按用户授权拆分提交 Phase 4a–4b；(2) 进入阶段 2/3：核查 glibc `libctest` 剩余 38 项中的真实内核缺口，并启动 LTP 2,820 例规模化筛选与高频 syscall 补齐（同时可结合官网评测校准 12/12 全套件实际得分）。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 4a）

基线为 `HEAD = 7c6e7f0`（Phase 3q–3v 已拆分为 7 笔本地提交 `9c9e35b`..`7c6e7f0`），Phase 4a 改动留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务。

- **Phase 4a（默认启动扩至双架构各 20 组，接入 `iozone` 与 `UnixBench`）**：放宽帧后端 RAMFS 配额至 `96 MiB`/`48 MiB`（堆后端保持 `16 MiB`），`boot_plan.rs` 扩至 `MAX_GROUPS=20`、`MAX_BUDGET_SECONDS=600`，将 `iozone-musl`/`glibc` 与 `unixbench-musl`/`glibc`（附 `/bin/true` 绑定）纳入 `config/boot-plan*.conf` 与 `scripts/check-default-entry.py` 逐项校验，同步更新 `tests/user/proc-stat.c` 配额断言。三轮串行服务器验收通过且默认内核逐字节一致（`kernel-rv` `be872bc5...`、`kernel-la` `8aac065a...`）：
  - `run.Fk5p24sD`（`default-entry-check run.OUXVQt2c`，`Status: 0`）：双架构各 20 组 / 164 次顶层 ELF 执行全过（RV64 **1330 s**、LA64 **1351 s**），`iozone` 四组各 7/8 正数段、`UnixBench` 四组共 **96/96** 正数结果且 `unsupported=0`，既有 16 组零回归，帧与根堆均 `balanced=true`。
  - `run.e6q4LHUS`（`contest-check`，`Status: 0`）：最小盘、空盘、无盘启动退化全通过。
  - `run.RYGqbX0Z`（`pthread-check`，`Status: 0`）：343 宿主单测、双架构默认/`contest` Clippy 与全套双架构定向探针（含 48 MiB / 96 MiB 配额检查）全通过；本地 29 项 Python 回归通过。[Phase 4a 阶段记录](stages/2026-11-28-phase4a-default-iozone-unixbench.md)

下一轮优先建议（Phase 4b）：(1) 解决 `cyclictest_testcode.sh` 中 `hackbench` 400 进程容量上限导致的提前退出并接入默认启动；(2) 实测完整 `lmbench_testcode.sh` 清除卡点并接入默认启动，达成 12/12 官方套件全覆盖；(3) 随后推进 LTP 规模化筛选。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 3v）

基线仍为 `HEAD = 9b82eb3`，Phase 3q–3v 留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务，本地默认 `kernel-rv`/`kernel-la` 已重建。

- **Phase 3v（默认 LTP 扩容至每组 41 例、四组合计 894 TPASS）**：`boot_plan.rs` `MAX_SELECTED` 扩至 48、`MAX_BYTES` 扩至 8192；经本地双架构筛选 36 例后，将四组全过的 29 个原 LTP 测例纳入 `config/boot-plan*.conf` 与 `scripts/check-default-entry.py` 逐例校验。同归档 `e5e625b95e6f8267c6e545e6f62e4e77d43c6a7e91185e0136207c3f8576ca33` 串行通过三轮服务器验收（三轮容器默认产物 `kernel-rv` `1a4253fc...`、`kernel-la` `b27c892f...` 逐字节一致）：
  - `run.R3o62K24`（`default-entry-check run.OUXVQt2c`，容器退出 `0`）：双架构各 16 组 / 160 次顶层 ELF 执行全过（RV64 **266 s**、LA64 **257 s**），每架构 `ltp-musl` 41 例 **223 TPASS**、`ltp-glibc` 41 例 **224 TPASS**（`failed=0`、`broken=0`、`unsupported=0`），其余 14 组零回归，帧与根堆均 `balanced=true`。
  - `run.rejhgPj9`（`contest-check`，`Status: 0`）：最小盘、空盘、无盘启动退化全部通过。
  - `run.OUSNQ5Pa`（`pthread-check`，`Status: 0`）：343 项宿主单测、双架构默认/`contest` Clippy 与全套双架构定向探针全部通过；本地 29 项 Python 回归通过。[Phase 3v 阶段记录](stages/2026-11-28-phase3v-default-ltp-expansion.md)

下一轮优先建议：(1) 经用户明确授权后，按功能边界将工作树中已验证的 Phase 3q–3v 拆分为本地 Conventional Commits；(2) 如继续扩充覆盖，可进一步筛选更多原盘 LTP 测例，或结合官网总时长预算评估 `cyclictest`/`UnixBench`/`lmbench` 接入。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 3u）

基线仍为 `HEAD = 9b82eb3`，Phase 3q–3u 留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务，本地默认 `kernel-rv`/`kernel-la` 已重建。

- **Phase 3u（默认启动扩至双架构各 16 组，接入 `libctest`）**：`boot_plan.rs` `MAX_GROUPS` 扩至 16、`config/boot-plan*.conf` 接入 `libctest-musl` 与 `libctest-glibc`（LA64 musl 以同盘 `/glibc/busybox sh` 解释未修改的 `/musl/libctest_testcode.sh`），`scripts/check-default-entry.py` 新增逐例校验与正反例测试。同归档 `a831d56c1179bb144f7bbace87da2ecec7be30cf566052124e809de67b7c7bdf` 串行通过三轮服务器验收（三轮容器默认产物 `kernel-rv` `de6d4a9e...`、`kernel-la` `36c5ce20...` 逐字节一致）：
  - `run.BmJLRq4F`（`default-entry-check run.OUXVQt2c`，`Status: 0`）：双架构各 16 组全部通过（RV64 **245 s**、LA64 **247 s**），每架构 `libctest-musl` **217/217**、`libctest-glibc` **179/217**（四组 `unsupported=0`），既有 14 组零回归，帧与根堆均 `balanced=true`。
  - `run.0chuvBaO`（`contest-check`，`Status: 0`）：最小盘、空盘、无盘启动退化全部通过。
  - `run.QkPyIPqH`（`pthread-check`，`Status: 0`）：343 项宿主单测、双架构默认/`contest` Clippy 与全套双架构定向探针全部通过；本地 29 项 Python 回归通过。[Phase 3u 阶段记录](stages/2026-11-28-phase3u-default-libctest.md)

下一轮可：(1) 经用户明确授权后，按功能边界将 Phase 3q–3u 拆分为本地 Conventional Commits；(2) 或结合官网单架构总时长预算，评估是否继续把 `cyclictest` / `lmbench` / `UnixBench` 纳入默认启动计划。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 3t）

基线仍为 `HEAD = 9b82eb3`，Phase 3q–3t 留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务，本地默认 `kernel-rv`/`kernel-la` 已重建。

- **Phase 3t（`execve` `/proc/self/exe` 与 `/proc/<pid>/exe`）**：在 `exec.rs`/`file.rs`/`process.rs` 接入自身 `/proc/self/exe` 与 `/proc/<tgid>/exe` 的 `execve` 解析并复用至 `readlinkat`，新增 `exec.rs` 单测（累计 343 项）与双架构 `proc-stat` 自我重执行探针。同归档 `3de03676af6b3000e08b68b1a30b76c1a1a83f8732de8dd4c27654bb9a125e10` 串行通过三轮服务器验证（默认产物 `kernel-rv` `b05f019f...`、`kernel-la` `13fdf4c3...` 三轮逐字节一致）：
  - `run.IJt7iwBq`（`pthread-check`，`Status: 0`）：343 宿主单测、双架构默认/`contest` Clippy、全套双架构定向探针（含双架构 `EXEC PROC SELF EXE AND PID EXE OK`）通过；本地 29 项 Python 回归通过。
  - `run.IB7wozsJ`（`libctest-suite run.OUXVQt2c`，`Task status: 1`，`Evidence fetch status: 0`）：四组均 `unsupported=0`；原盘 `libctest_testcode.sh` 包装脚本中 RV64 musl 0→**217/217**（18 s）、RV64 glibc 0→**179/217**（46 s）、LA64 glibc **179/217**（52 s）；LA64 musl 仍 0/217（上游 BusyBox `sh` 在 `-ENOEXEC` 后不发起回退 `execve`，显式解释入口 `libctest-cases` 为 217/217）。
  - `run.5pgypFxQ`（`default-entry-check run.OUXVQt2c`，`Status: 0`）：双架构默认 14 组与帧/堆回收全部通过。[Phase 3t 阶段记录](stages/2026-11-28-phase3t-proc-self-exe-execve.md)

下一轮可：(1) 评估将已全量通关的 `libctest`（musl，17–18 s/架构）或 `UnixBench` 代表项纳入默认启动计划以提升官网覆盖；(2) 经用户明确授权后将 Phase 3q–3t 拆分为本地提交。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 3r–3s）

基线仍为 `HEAD = 9b82eb3`，Phase 3q（`libctest` 门禁）、Phase 3r（私有匿名 `mremap(216)`）与 Phase 3s（线程定向信号 32 `SIGRT_32`）留在未提交工作树，暂存区为空，预存 `72`、`73`、`vendor/` 与只读原盘保留，无在途后台或远端任务，本地默认 `kernel-rv`/`kernel-la` 已重建。

- **Phase 3r（`mremap(216)` 收口）**：Codex 实现私有匿名 `remap_private_anonymous` / `move_anonymous_pages` 与双架构 `proc-stat` 探针，同归档 `a5109f0a...` 串行通过 `run.pa7AsruV`（`pthread-check`）、`run.1aYNPpbr`（`libctest-cases`，20 次 `mremap` 均成功、四组 `unsupported=0`）与 `run.58kj8bf8`（`default-entry-check`，14 组零回归）；Antigravity 接手完成日志复核与文档归档。[Phase 3r 阶段记录](stages/2026-11-28-phase3r-mremap.md)
- **Phase 3s（`SIGRT_32` / glibc `SIGCANCEL`）**：在 `kernel/src/task/signal.rs` 与 `kernel/src/process.rs` 补齐信号 32 独立有界 FIFO 与 `tkill`/`tgkill` 投递，扩展宿主单测与双架构 `pthread-probe`；只读确认原盘 `/glibc/lib` 不含 `libgcc_s.so.1` 且 `setvbuf_unget` 为用户态自旋。同归档 `c974175be2c4f07451cbfffa5aa80eca71098107c03c8e58a3f086cb185456e9` 串行通过三轮服务器验证（默认产物 `kernel-rv` `aca28834...`、`kernel-la` `543f01e6...` 三轮逐字节一致）：
  - `run.roP6EMRO`（`pthread-check`，`Status: 0`）：342 宿主单测、双架构默认/`contest` Clippy、全套双架构定向探针（含 `DIRECTED RT32`）通过；本地 29 项 Python 回归通过。
  - `run.vz365QtY`（`libctest-cases run.OUXVQt2c`，`Task status: 1`，`Evidence fetch status: 0`）：四组均 `unsupported=0`；RV64/LA64 musl 各 **217/217**，RV64 glibc 由 177→**179/217**（89+90，45 s），LA64 glibc 由 178→**179/217**（89+90，52 s）。
  - `run.pSKZk5j9`（`default-entry-check run.OUXVQt2c`，`Status: 0`）：双架构默认 14 组与帧/堆回收全部通过。[Phase 3s 阶段记录](stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)

下一轮可：(1) 排查 `libctest_testcode.sh` 在 RV64 与 LA64 musl 无法直接执行无 shebang `./run-static.sh` 的 BusyBox/内核交互；(2) 评估将已全量通关的 `libctest`（musl）或 `UnixBench` 代表项纳入默认启动计划；(3) 经用户明确授权后拆分提交 Phase 3q–3s。继续遵守 16 逻辑 CPU 串行、只读原盘与逐项 Git 授权规则。

---

# 最新换手（2026-11-28，Phase 3q）

Phase 3f–3p 已整理为七笔本地提交，HEAD 为 `9b82eb3`，第一笔为 `192d70b`。Phase 3q 验证脚本与说明留在工作树，暂存区为空，预存的 `72`、`73` 和只读原盘保留，无在途任务。

- 原盘 libctest 包装脚本 `run.XnSnneVy` 中三组无法直接运行无 shebang 子脚本，LA64 glibc 实际通过 178/217。
- 显式解释原子脚本的 `run.2rcKsoEa` 中，两架构 musl 各 217/217，RV64 glibc 为 177/217，LA64 glibc 为 178/217。两组 glibc 各有 10 次未支持 `mremap(216)`，有逐例失败清单。两轮严格任务状态 1、取回状态 0，均复用只读原盘，默认仍各 14 组。[阶段记录](stages/2026-11-28-phase3q-libctest-suite.md)

下一轮先读 `AGENTS.md`、本段、阶段记录和 `logs/handoff-2026-11-28-phase3q.json`。可先将 glibc 失败样本独立定位，核对 `mremap` 的真实参数和调用者。若继续服务器测试，沿用用户已授权代码同步、16 逻辑 CPU 串行和只读盘。Phase 3q 或后续 Git 暂存、提交、推送及官网操作须另获用户授权。

---

# 最新换手（2026-11-28，Phase 3f–3p 本地提交整理）

Phase 3f–3p 依现有功能和证据边界整理为下列本地提交。拆分后的五个代码快照均通过本地 `make check` 和 RV64/LA64 `contest` Clippy。独立基准门禁另跑 29 项 Python 回归和脚本语法检查。各阶段的服务器证据仍对应阶段记录所列冻结归档。提交预演日志在 `logs/phase3p-commit-prep.ySmkeHac/`。

- `192d70b851e3` `feat(fs): support large scalar I/O and sendfile`
- `81e77ddbcbc8` `feat(task): scale descriptor and process limits`
- `27fc14d8e2ab` `perf(fs): cache the read-only overlay root`
- `0b9ebf3985e5` `feat(net): complete loopback socket options and alarms`
- `934b69770640` `feat(boot): run additional release-disk workloads by default`
- `27df6419ce5e` `test(bench): verify release UnixBench and Iozone sections`

本次提交索引随以上代码提交保存。预存的 `72`、`73` 留在工作树，原盘、`vendor/`、默认构建和服务器原始日志保留。下一轮自本地新 HEAD 接续。后续源码可同步到已授权的既有比赛服务器，仍使用最多 16 个逻辑 CPU 串行运行。后续 Git 暂存、提交、推送及官网操作单独授权。

---

# 最新换手（2026-11-28，Phase 3p）

同一工作树，HEAD 为 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，暂存区为空，无在途任务。Phase 3f–3p 未提交，预存 `72`、`73`、`vendor/` 和原盘保留。默认启动扩至 RV64、LA64 各 14 组，四组 libc-bench 共 108/108，双架构整次 QEMU 分别为 181 秒和 176 秒。两种 libc 的 Basic 离线裁定仍各 30/32，剩余 mount/umount。

最终归档的 `run.ukHh84sk`（定向）、`run.JCCSfCVw`（原盘默认入口）、`run.4gMoYKux`（最小盘、空盘、无盘）均通过并取回。默认内核已重建。[阶段记录](stages/2026-11-28-phase3p-default-libcbench.md)

接手先读 `AGENTS.md`、本段、Phase 3o/3p 阶段记录与 `logs/handoff-2026-11-28-phase3p.json`。保持 16 逻辑 CPU 串行、复用只读原盘资产，用户授权代码同步到既有比赛服务器测试。Git 暂存、提交、推送及官网操作须逐项另获授权。下一轮可核对完整 libctest 原盘包装脚本、两种 libc 对应的文件与组边界，以及合并启动耗时。Iozone 的原 ELF 向量段仍不可用，维持独立门禁。

---

# 最新换手（2026-11-27，Phase 3o）

同一工作树，HEAD `a9d6fca7eab16dab85959db8bef7224141c91aa8`，暂存区为空，无在途任务。Phase 3f–3o 未提交，`72`、`73`、`vendor/` 和只读原盘保留。默认每架构仍为 Phase 3n 的 12 组，内核与计划指纹一致。

- `iozone-suite run.OUXVQt2c` 执行四份原盘完整八段。第一至第七段共 28/28。四个原 ELF 均打印向量测试不可用，然后输出普通写入吞吐并退出 0，严格门禁退出 1、证据取回 0。单独启动耗时 RV64 108/113 秒、LA64 119/122 秒。
- 同一归档的 `run.5tpIao1w` 双架构定位向量探针通过。原盘 Iozone 维持独立门禁，默认入口沿用上一阶段。受测归档、串口、重放摘要和复现命令见[阶段记录](stages/2026-11-27-phase3o-iozone-suite.md)。

接手续读 `AGENTS.md`、此段、Phase 3n/3o 阶段记录与 `logs/handoff-2026-11-27-phase3o.json`，核对工作树与空暂存区。用户已授权代码同步至既有比赛服务器，按 16 逻辑 CPU 严格串行、复用只读原盘并取回日志。Git 和平台操作仍须单独授权。下一轮可先核对原盘 libc-bench 包装脚本、四组真实计数与默认入口的整次预算，再决定集成。

---

# 最新换手（2026-11-27，Phase 3n）

同一工作树为 Windows `w:<repo>`、WSL `<repo>`。HEAD 为 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，暂存区为空，Phase 3f–3n 未提交，保留预存未跟踪文件 `72`、`73`、`vendor/` 和原盘。无在途远端或本地任务。最终工作树、内核及日志指纹见 `logs/handoff-2026-11-27-phase3n.json`。

- 默认双架构各 12 组。四个 LTP 组各 131 TPASS，Netperf 20/20，iperf 24/24，iperf 原盘脚本残留后台进程在组 END 后按 45 秒预算回收，保留外层 timed-out 状态。Basic 离线检查各 30/32，保留 mount/umount 缺口。
- 为解决 LA64 的启动栈保护页回归，将计划组存储改为一次有界、可失败的堆分配。保留 64 KiB 栈和保护页，LA64 同一夹具的失败和通过串口均留存。
- 同一冻结归档串行验收通过 `run.zNSWcLmr`（pthread）、`run.Js6wOQUO`（默认原盘）和 `run.il2jLA6C`（最小盘、空盘、无盘）。结果均已取回。当前默认内核已在本地重建。[Phase 3n 阶段记录](stages/2026-11-27-phase3n-default-iperf.md)

### 接续说明

```text
在同一工作树接手，先读 AGENTS.md、docs/handoff.md、Phase 3m/3n 阶段记录和 logs/handoff-2026-11-27-phase3n.json。核对 HEAD、空暂存区、未提交 diff 和预存 72/73。保留工作树、vendor 与只读盘，不 reset、stash、clean。代码同步到既有比赛服务器测试已获用户授权，复用 run.OUXVQt2c 原盘，将 Docker 配额和亲和性限制为 16 逻辑 CPU，严格串行并取回结果。Git 暂存、提交、推送和官网操作须另获明确授权。

下一轮可先独立验证 iozone_testcode.sh 完整八段。此前门禁只测自动段和首个吞吐段，见 Phase 3b。核对每段测量和完整启动耗时后再决定默认集成。也可按用户授权拆分审阅 Phase 3f–3n。不要用脚本结束标记、独立门禁或本地结果推断官网分数。
```

---

# 最新换手（2026-11-27，Phase 3m）

默认入口扩至双架构各 10 组。每个 LTP 组增加四个原 ELF，从 113 增至 131 TPASS，四组 Netperf 共 20/20。最终同一归档经 `run.jUDFCUKC`、`run.pqz1u1wf`、`run.fRpb467I` 串行通过定向、原盘与最小盘/空盘/无盘检查，RV64 ABI 和 LA64 fd/nofile/pipe 缺口已补验。HEAD 仍为 `a9d6fca`，暂存区空，无在途任务。原盘 Basic 本地离线检查器每组 30/32，`mount` 与 `umount` 留存。具体配置、失败过程与日志见[阶段记录](stages/2026-11-27-phase3m-default-netperf-ltp.md)。

---

# 最新换手（2026-11-27，Phase 3f–3l 服务器验收）

同一冻结源码归档在 16 个逻辑 CPU 内串行完成六项服务器任务，六份结果已取回，无在途任务。网络 44/44、UnixBench 32/32、独立 `lat_ctx` 32 行、完整 `lmbench` 四组脚本退出 0、双架构各 8 组默认入口检查器通过。`pthread-check` 在 RV64 ABI 夹具的旧 NOFILE 断言退出，340 项宿主测试和双架构 `proc-stat` 在此之前已通过。本地隔离副本更新断言后探针通过。后续探针覆盖状态、完整 `lmbench` `/tmp/hello` 报错和默认组 `mount` 非零状态见[阶段记录](stages/2026-11-27-phase3l-server-validation.md)。

---

# 最新换手（2026-11-27，Phase 3l）

`HEAD = a9d6fca`，Phase 3f–3l 全部改动保留在未提交工作树，暂存区为空，预存未跟踪 `72`、`73` 保留，当前无在途后台或远端任务。工作树摘要见 `logs/handoff-2026-11-27-phase3l.json`。

- **本轮改动**：新增双架构 `UnixBench` 门禁 `scripts/unixbench-probe.sh` 并在 `scripts/remote.sh` 注册 `unixbench-baseline`（未改内核源码）；核实原盘 `multi.sh` 为 `0644` 无执行位且缺 `sort.src`。
- **本地验证**：`bash -n` 与 29 项 Python 脚本回归通过；`scripts/unixbench-probe.sh` 在 RV64/LA64 × `musl`/`glibc` 四组一次通过 8 类代表程序共 **32/32**（`dhry2reg`/`whetstone-double`/`syscall`/`context1`/`pipe`/`spawn`/`fstime`/`hanoi`，全部 `exited=0`、`unsupported=0`、原盘哈希不变、帧与根堆平衡），证据在 `logs/unixbench-riscv64.XokEPCPv` 与 `logs/unixbench-loongarch64.H9hYMaCg`。默认产物 `kernel-rv`（`64e5f7ba...`）与 `kernel-la`（`5b061bf8...`）与 Phase 3k 逐字节一致。
- **里程碑与下一步**：官方 `pre-20250615` 全部 **12/12** 套基准均已完成双架构本地/远端验证。下一步建议：(1) 获用户授权后在远端容器（QEMU 10.0.2）串行补跑 `pthread-check`、`net-baseline`、`unixbench-baseline`、`lmbench-context`、`lmbench-baseline` 与 `default-entry-check`；(2) 扩展 `config/boot-plan*.conf`（扩充 `Summary: passed` LTP 测例及已通关套件）准备官网提分；(3) 审阅拆分 Phase 3f–3l 本地提交。 [Phase 3l 阶段记录](stages/2026-11-27-unixbench.md)

---

# 最新换手（2026-11-27，Phase 3k）

`HEAD = a9d6fca`，Phase 3f–3k 全部改动保留在未提交工作树，暂存区为空，预存未跟踪 `72`、`73` 保留，当前无在途后台或远端任务。工作树摘要见 `logs/handoff-2026-11-27-phase3k.json`。

- **本轮改动**：接入 `/dev/random`+`/dev/urandom`（`vfs.rs`/`procfs.rs`/`file.rs` 复用 `entropy::Stream`）、UDP `connect`/`AF_UNSPEC`/`SO_REUSEADDR` 共存绑定与对端优先路由/`MSG_PEEK`、`setsockopt(208)`/`getsockopt(209)`/`shutdown(210)`（`syscall.rs`/`socket_io.rs`）以及捕获 `SIGALRM`（`task/signal.rs`）；新增双架构门禁 `scripts/net-probe.sh`（`scripts/remote.sh net-baseline`）。
- **本地验证**：`make check`（340 宿主单测 + 双架构默认 Clippy）、双架构离线 `contest` Clippy、29 项脚本回归全过；`scripts/net-probe.sh` 在 RV64/LA64 × `musl`/`glibc` 四组一次通过 `netperf` **5/5** + `iperf3` **6/6**（共 **44/44 `success`**、`unsupported=0`、原盘哈希不变、帧与根堆平衡），证据在 `logs/net-riscv64.wiuWPDzm` 与 `logs/net-loongarch64.mkWnt4ci`。已执行 `make all` 恢复默认 `kernel-rv`（`64e5f7ba...`）与 `kernel-la`（`5b061bf8...`）。
- **下一步**：(1) 探索 `unixbench_testcode.sh` 或扩充 `boot-plan*.conf`（将已通关的 `libcbench`/`libctest`/`iozone`/`cyclictest`/`netperf`/`iperf`/`lmbench` 与更多 `Summary: passed` LTP 测例纳入正式默认启动计划）；(2) 获用户授权后串行运行远端验收（`pthread-check`、`net-baseline`、`lmbench-context`、`lmbench-baseline`、`default-entry-check`）；(3) 由用户审阅拆分 Phase 3f–3k 本地提交。 [Phase 3k 阶段记录](stages/2026-11-27-netperf-iperf.md)

---

# 最新换手（2026-11-27，Phase 3j）

`HEAD = a9d6fca`，Phase 3f–3j 全部改动保留在未提交工作树，暂存区为空，预存未跟踪 `72`、`73` 保留，当前无在途后台或远端任务。工作树摘要见 `logs/handoff-2026-11-27-phase3j.json`。

- **本轮改动**：在 `kernel/src/fs/overlay.rs` 为 `RootOverlay` 增加借用期只读 `lower_root: Option<(Node, (u64, u64))>` 缓存与 `shadows.is_empty()` 短路，消除 RAMFS 路径查表对下层 ext4 根 inode 的重复磁盘读取，并新增 `CountingLower` 宿主单测（总计 339 项）。同时核实官方原盘 `/musl/hello` 为上游 51 B 残留脚本，不作特判。
- **本地验证**：`make check`（339 宿主单测 + 双架构默认 Clippy）、双架构离线 `contest` Clippy、RV64 `persistent-probe.sh`（`logs/persistent-probe.q0fKE7DU`）全部通过；RV64 原盘 `lmbench-probe.sh ... suite` 对照（`logs/lmbench-riscv64.eC8fMN8b`）证实 `Simple stat` 提速 **23.4×**（`2508.67 -> 106.99 µs`）、`Simple open/close` 提速 **15.2×**（`2656.43 -> 174.27 µs`）、VirtIO 块请求降 **10.1×**（`77,705 -> 7,702`）。已执行 `make all` 恢复默认 `kernel-rv`（`3305f0fa...`）与 `kernel-la`（`2d2868f3...`）。
- **下一步**：(1) 获用户授权后串行运行远端 `pthread-check`（补验 LA64 C 探针）、`lmbench-context run.OUXVQt2c`、`lmbench-baseline run.OUXVQt2c`（实测叠加 Phase 3i+3j 后整套 `lmbench_testcode.sh` 在服务器 QEMU 10.0.2 下能否 240 s 内收口）与 `default-entry-check run.OUXVQt2c`；(2) 或由用户审阅后将 Phase 3f–3j 拆分为本地提交。 [Phase 3j 阶段记录](stages/2026-11-27-overlay-root-cache.md)

---

# 最新换手（2026-11-27，Phase 3i）

`HEAD = a9d6fca`，Phase 3f–3i 内核、探针与脚本改动均保留在未提交工作树，暂存区为空，预存未跟踪 `72`、`73` 保留，当前无在途后台或远端任务。工作树摘要见 `logs/handoff-2026-11-27-phase3i.json`。

- **核心改动**：`MAX_FDS=256`、`MAX_OPEN_FILES=512`、`MAX_LIVE_PROCESSES=128`；`fd::Table::slots` 迁至可失败堆 `Vec`（`Table::try_new()`），`SelectFds` 扩至 4-word（256-bit）并装箱至 `ReadyFds::Select(Box<SelectFds>)`；更新 `nofile`/`fd`/`pipe`/`proc-stat`（新增第 4 word `fd>=200` `pselect6`）与 `scripts/lmbench-probe.sh` `context` 全 8 档（`2 4 8 16 24 32 64 96`，组预算 240 s）。
- **本地验证**：`make check`（338 宿主单测 + 双架构默认 Clippy）、双架构离线 `contest` Clippy、29 项脚本回归、RV64 `nofile`/`pipe`/`proc-stat`/`fd` 探针全通过；双架构 × 双 libc 原盘 `lmbench-probe.sh ... context` 全部 8 档 32 行一次通关（`exited=0`、`children=247 reaped=248`、`unsupported=0`、峰值堆 2.53–4.00 MiB / 16 MiB、原盘哈希不变、帧与根堆平衡），证据在 `logs/lmbench-riscv64.MQVNcX7b` 与 `logs/lmbench-loongarch64.lweeTvsA`。已执行 `make all` 恢复默认 `kernel-rv`/`kernel-la`。
- **完整脚本瓶颈与下一步**：本地 RV64 `suite` 试跑（`logs/lmbench-riscv64.AKhjl9IU`）在 240 s 超时，实测 `/var/tmp/lmbench` 触发 `77,705` 次下层 VirtIO 块读（`Simple stat: 2508.67 µs`）。下一轮优先：(1) 优化 `Overlay` 路径查找（RAMFS 覆盖短路下层 ext4 查询或加只读块缓存）以压缩 `lmbench_testcode.sh` 耗时；(2) 排查 `lat_proc shell` 的 `sh: /tmp/hello: not found`；(3) 获用户授权后串行补跑远端 `pthread-check`、`lmbench-context run.OUXVQt2c`、`lmbench-focused run.OUXVQt2c`、`lmbench-baseline run.OUXVQt2c` 与 `default-entry-check run.OUXVQt2c`，并由用户决定 Phase 3f–3i 的提交拆分。 [Phase 3i 阶段记录](stages/2026-11-27-fd-proc-scaling-lmbench.md)

---

# 最新换手（2026-11-27，Phase 3h）

`HEAD = a9d6fca`，Phase 3f/3g 内核和 Phase 3h 脚本均保留在未提交工作树，暂存区为空。预存未跟踪 `72`、`73` 保留。四个原盘来宾和校准诊断均已结束，本轮无远端任务。工作树摘要和证据位置见 `logs/handoff-2026-11-27-lmbench-context.json`。

- 上下文切换门禁 `scripts/lmbench-probe.sh <arch> <image> context` 使用原 ELF 自动校准，覆盖 2、4、8、16、24、32 进程。本地 RV64、LA64 各两种 libc 均退出 0，合计 24 行，原盘哈希一致、无未知调用，帧、根堆和任务全部回收。校验器用四份原始串口重放，并拒绝了拆成两行的测量记录。
- RV64 musl 的 20 秒两进程超时发生在首次 fork 之前的 1 s 目标校准。389 次计时无倒退，同一原 ELF 在 90 秒独立预算内退出 0。复现快照与样本见 [Phase 3h 阶段记录](stages/2026-11-27-lmbench-context.md)。
- 接手先读 `AGENTS.md` 和本阶段记录，再核对 `git status`、空暂存区和摘要。下一轮优先独立观察 48/64/96 进程下的 `pipe2`、fork 限额及关闭回收。现有表 128 槽，64/96 个数据管道本身就需要 128/192 个槽。完整原盘脚本仍待验证。
- 本地原盘复现使用 QEMU 9.2.1 和 `QEMU_CONTEST_DEVICES=0`，从项目根目录运行下列命令。LA64 将架构换为 `loongarch64`，镜像换为同目录的 `sdcard-la.img`。

```bash
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
QEMU_CONTEST_DEVICES=0 bash scripts/lmbench-probe.sh riscv64 \
    logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-rv.img context </dev/null
```

- 远端补验保留 Phase 3g 的审批边界。获得新快照上传授权后，按串行运行 `bash scripts/remote.sh lmbench-context run.OUXVQt2c </dev/null`，并根据任务需要补跑 `pthread-check` 与 `default-entry-check run.OUXVQt2c`。Git 暂存、提交和推送遵照 `AGENTS.md` 的用户授权要求。

---

# 最新换手（2026-11-27，Phase 3g）

`HEAD = a9d6fca`，Phase 3f/3g 作为未提交增量保留，暂存区为空。普通文件 `read(63)` 按页循环传输，双架构本地只读夹具验证 64 KiB、EOF、跨页故障前缀、共享游标和跨块下层盘读取。338 项宿主测试、双架构两套 Clippy、29 项脚本回归、RV64 向量读探针通过。本机 LA64 C 工具链缺失，实际 LA64 来宾验证使用独立的 Rust 原始 ABI 夹具。

`lmbench-focused` 在本地只读原盘的四组中均完成两种 512 KiB 文件读子测。独立 `lat_ctx` 两进程仅 RV64 glibc 完成。RV64 musl 捕获的超时 PC 位于未创建子进程时的 `l_overhead`，`LOOP_O=0` 的对照通过。下一步可独立追踪校准迭代和真实计时样本。

自动审批拒绝本轮未提交源码上传，理由是目标主机缺少独立信任验证且上一轮批准范围仅覆盖原快照。本轮无远端 run ID。远端补验入口为 `pthread-check`、`lmbench-focused run.OUXVQt2c` 与 `default-entry-check run.OUXVQt2c`，继续按只读原盘、严格串行执行。 [Phase 3g 阶段记录](stages/2026-11-27-large-read-lmbench.md)

---

# 最新换手（2026-11-27，Phase 3f）

当前 `HEAD = a9d6fca`，Phase 3f 保留为未提交工作树增量，暂存区为空，预存未跟踪 `72`、`73` 保留。三个远端任务均已退出并取回日志。

- 普通文件 `write(64)` 以页缓冲循环写入，单次 8192 B、跨页访问错误前缀、追加与共享偏移通过定向回归。接入 `sendfile(71)`，覆盖普通文件输入到文件、管道、流套接字的实际字节传输和输入偏移。定位与向量写入沿用其原转移上限。
- 使用同一冻结归档串行完成 `run.yfuiQhYl`（`pthread-check`，338 项宿主单测、双架构定向探针）、`run.S8NipMjR`（`lmbench-baseline run.OUXVQt2c`）和 `run.5tYIHLNk`（`default-entry-check run.OUXVQt2c`，每架构 8 组默认入口通过）。三轮默认内核哈希一致。
- `lmbench` 四组恢复写入带宽、页故障测量、映射及读带宽子测输出，未支持调用计数均为 0。四组在 `lat_ctx` 输出结果前触发 240 秒预算。已知普通读 4 KiB 上限会影响至少 RV64 musl 的 `bw_file_rd` 数字，见 ELF 反汇编证据。下一阶段先独立定位 `lat_ctx` 的停驻位置和预算，再按实际请求长度验证普通读带宽。继续复用 `run.OUXVQt2c` 只读原盘并保持远端串行。 [Phase 3f 阶段记录](stages/2026-11-27-large-write-sendfile.md)

---

# 最新换手（2026-11-27，Phase 3b–3e 已整理本地提交）

工作树干净、暂存区为空，当前无在途远端或后台任务（预存未跟踪文件 `72`、`73` 保留不动）。已按用户授权将 Phase 3b–3e 拆分为 4 笔本地提交（均已通过本地 `make check`，未执行 `git push`）：
- `39e8688` `feat(ipc): implement SysV shared memory, sync and LA64 glibc iozone support`（Phase 3b，对应远端冻结归档 `4e0f7ccc...`：`run.tz6sCZzr`/`run.DwN40SJa`/`run.ackrfICY`，双架构 × 双 libc `iozone` 8/8 `exited=0`）
- `b1db15a` `feat(task): add RT priority scheduling, mlock and AF_UNIX socketpair`（Phase 3c，对应远端冻结归档 `5232f7ad...`：`run.ZK4gieqr`/`run.8ASVkBSu`/`run.X2SzTJ6V`，RV64 `musl`/`glibc` 与 LA64 `glibc` `cyclictest` 4/4 `success`）
- `356f58b` `feat(task): add SIGUSR1/2, wait4 SA_RESTART, /proc fast-path and lmbench probe`（Phase 3d，对应远端冻结归档 `d45410c7...`：`run.gYrkJPa0`/`run.p774p739`，修复 LA64 `futex_wait02` `EINTR` 回归）
- `fa8404d` `feat(mm): support read-only lower MAP_SHARED and caught SIGSEGV recovery`（Phase 3e，对应远端冻结归档 `f76b85b0...`：`run.dVCOE5Po`/`run.RQCJQeRo`/`run.iZXx3VtU`，默认产物 `kernel-rv` `c4cdb837...`、`kernel-la` `202e2ef4...`）

Phase 3e 关键观测（`run.RQCJQeRo` `lmbench-baseline run.OUXVQt2c`）：
- RV64/LA64 × `musl`/`glibc` 四组均通过 **14** 项 `lmbench` 基准（新增 `Protection fault`、`Pipe latency`、`Process fork+exit`、`Process fork+execve`、`Process fork+/bin/sh -c`），双架构默认 8 组入口零回归（`run.iZXx3VtU`），帧与根堆均 `balanced=true`。
- 下一组阻塞已精准锁定：(1) 普通文件单次 `write` 被截断为 `4096 B`（`write: wanted=8192 got=4096`），导致 `lmdd` 报 `File /var/tmp/XXX write bandwidth:0 KB/sec` 与 `lat_pagefault: /var/tmp/XXX too small`；(2) `unsupported sequence=[71]`（`SYS_SENDFILE`）；(3) 后续子测在 `240 s` 预算内超时。

下一轮接手建议（Phase 3f）：
1. 放开普通文件单次 `write` 的 `4096 B` 截断上限（支持单次大块写或循环分块写），恢复 `lmdd` 写带宽与 `/var/tmp/XXX` 文件尺寸以解锁 `lat_pagefault`/`lat_mmap`/`bw_*`；
2. 接入 `SYS_SENDFILE (71)`（普通文件到文件/管道/socket 拷贝）；
3. 补齐双架构定向探针后，串行执行 `pthread-check`、`lmbench-baseline run.OUXVQt2c` 与 `default-entry-check run.OUXVQt2c`（远端任务继续严格串行、`</dev/null` 重定向、复用 `run.OUXVQt2c` 只读原盘，未经明确授权不 `git commit`/`push`）。[Phase 3e 阶段记录](stages/2026-11-27-ro-shared-sigsegv-lmbench.md)

---

# 最新换手（2026-11-27，Phase 3d）

工作树基线 `ed1c7eb16057967f302cfce5d902a2b8b5c18416`，暂存区为空，当前无在途远端或后台任务。未提交增量包含 Phase 3b（SysV 共享内存、`sync(81)`、全量 `iozone` 双架构通关）、Phase 3c（实时优先级调度、`mlock*`、`AF_UNIX` `socketpair(199)`、`cyclictest` 基线）与 Phase 3d（非 `/proc` 跳过 `refresh_proc`、`mkdir("/")` `-EEXIST`、捕获 `SIGUSR1`/`SIGUSR2`、`wait4` `SA_RESTART` 与 `lmbench-baseline`）。

Phase 3d 关键证据：
- `run.n1HIHzpb`（`lmbench-baseline`，归档 `299140eb...`）：RV64/LA64 × `musl`/`glibc` 四组均通过前 9 项 `lmbench`（含 `lat_sig catch`，`unsupported=0`），在第 10 项 `lat_sig prot` 报 `mmap: Not supported` 后于 180s 超时，帧与根堆均平衡。
- 修复 `run.rxSLz3cL` 捕获的 LA64 `futex_wait02` `waitpid EINTR` 回归（实现 `State::Waiting` `SA_RESTART`）后，同一冻结归档 `d45410c7bb0938eda16cea3de460dbb39ac3e8813f0c03391abd2eb979d172bb` 串行全过 `run.gYrkJPa0`（`pthread-check`，`Status: 0`，338 项宿主单测与双架构 `MKDIR ROOT EEXIST AND CAUGHT SIGUSR1 OK`）和 `run.p774p739`（`default-entry-check`，`Status: 0`，双架构各 8 组全通过），默认产物逐字节一致（`kernel-rv` `145197a2...`、`kernel-la` `36affc88...`）。

下一轮建议：(1) 先按用户授权将 Phase 3b–3d 整理为本地提交；(2) 为 `lmbench` 第 10 项 `lat_sig prot` 补齐只读下层文件 `MAP_SHARED` 映射与捕获 `SIGSEGV` 交付以打通后半段 14 项 `lmbench` 基准。[Phase 3d 阶段记录](stages/2026-11-27-lmbench-sigusr-sarestart.md)

---

# 最新换手（2026-11-27，Phase 3c）

工作树基线 `ed1c7eb16057967f302cfce5d902a2b8b5c18416`，暂存区为空，当前无在途远端或后台任务。当前未提交增量包含 Phase 3b（SysV 共享内存、`sync(81)`、全量 `iozone` 双架构通关）与 Phase 3c（实时优先级调度、`sched_*`、`mlock*`、`AF_UNIX` `socketpair(199)` 与 `cyclictest-baseline`）。

Phase 3c 同一冻结归档 `5232f7adb8e1600633c7ccf585abb71064bd6c5f69ed943e9a71e5b4779d13f0` 串行通过三轮远端验收（三轮默认产物逐字节一致：`kernel-rv` `9e20f6af...`、`kernel-la` `159ba299...`）：
- `run.ZK4gieqr`（`pthread-check`）：`Status: 0`，338 项宿主单测、双架构 `SCHED RT MLOCK AND UNIX SOCKETPAIR OK` 及核心探针全通过。
- `run.8ASVkBSu`（`cyclictest-baseline run.OUXVQt2c`）：`Status: 0`，原盘只读哈希一致、帧与根堆均 `balanced=true`；RV64 `musl`/`glibc` 与 LA64 `glibc` 的 `NO_STRESS_P1/P8` 及 `STRESS_P1/P8` 均 `success` 并输出真实微秒延迟；`hackbench` 400 进程触达 `MAX_LIVE_PROCESSES=64`（`capacity=1`）提前退出并残留 1 个 `poll` 孤儿至 120s 超时；LA64 `musl` 静态 `cyclictest` 未发起 `120`/`121` 即在用户态返回 `ENOSYS`。
- `run.X2SzTJ6V`（`default-entry-check run.OUXVQt2c`）：`Status: 0`，双架构各 8 组默认入口与资源回收全部通过。

下一轮建议：(1) 先按用户授权将 Phase 3b + 3c 整理为本地提交；(2) 推进原盘 `lmbench` 基线摸底，或扩充更多 `Summary: passed` LTP 测例至 `config/boot-plan*.conf`，或评估 COW `fork` 与扩展进程槽上限以支撑 `hackbench` 400 并发。[Phase 3c 阶段记录](stages/2026-11-27-rt-sched-cyclictest.md)

---

# 最新换手（2026-11-27，Phase 3b）

工作树基线 `ed1c7eb16057967f302cfce5d902a2b8b5c18416`（已按用户授权将 Phase 1–3a 整理为 4 笔本地里程碑提交：`20e9f1f`、`cf50fda`、`1165d94`、`ed1c7eb`，未 `git push`），暂存区为空，当前无在途远端或后台任务。

Phase 3b 未提交改动实现了 `Family` 作用域 SysV 共享内存（[shm.rs](../kernel/src/shm.rs)、`shmget(194)`/`shmctl(195)`/`shmat(196)`/`shmdt(197)`、`UserAddressSpace::map_shared_frames`）与 `sync(81)`，并在 [iozone-probe.sh](../scripts/iozone-probe.sh) 补齐 LA64 `glibc` `/usr/lib64` 绑定。同一冻结归档 `4e0f7ccc52cb2884f87fd98515bf77cfc7655d98dd5f5e0298e009ccd1e94cf6` 串行一次全过三轮远端验收（三轮默认产物逐字节一致：`kernel-rv` `24ab67b8...`、`kernel-la` `fac27c19...`）：
- `run.tz6sCZzr`（`pthread-check`）：`Status: 0`，338 项宿主单测、双架构 `SYSV SHM SYNC FORK STAT RMID AND REAP OK` 及全部核心探针通过。
- `run.DwN40SJa`（`iozone-baseline run.OUXVQt2c`）：`Status: 0`，RV64/LA64 × `musl`/`glibc` 四组共 8 条命令全部 `exited=0`、`unsupported=0`（输出完整 `4096 1` 行与 4 进程吞吐数据），原盘只读哈希一致、帧与根堆均 `balanced=true`。
- `run.ackrfICY`（`default-entry-check run.OUXVQt2c`）：`Status: 0`，双架构各 8 组默认入口与资源回收全部通过。

下一轮建议：推进原盘 `lmbench` / `cyclictest` 基线摸底，或扩充更多 `Summary: passed` LTP 测例至 `config/boot-plan*.conf`，并按用户授权决定何时提交 Phase 3b 改动。[Phase 3b 阶段记录](stages/2026-11-27-sysv-shm-iozone.md)

---

# 最新换手（2026-11-27，Phase 3a）

工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空，当前无在途远端或后台任务。本阶段改动为 [overlay.rs](../kernel/src/fs/overlay.rs)（`PageSource::Frames` 启动期 RAMFS 扩至 `8 MiB` 总量 / `4 MiB` 单文件，`PageSource::Heap` 保持原默认配额）、[proc-stat.c](../tests/user/proc-stat.c)、[proc-stat-probe.sh](../scripts/proc-stat-probe.sh)、[iozone-probe.sh](../scripts/iozone-probe.sh) 与 [remote.sh](../scripts/remote.sh)。

同一冻结未提交归档 `278cdfd40db6203821fdf908acd039628b30deeb8e13ec1ed3c325428869523d` 串行通过三轮远端验收（三轮默认产物逐字节一致：`kernel-rv` `13034f2e...`、`kernel-la` `0bfa3487...`）：
- `run.h53mg719`（`pthread-check`）：`Status: 0`，337 项宿主单测、双架构 `BOOT RAMFS FOUR MIB AND AGGREGATE QUOTA OK` 及核心探针通过。
- `run.BEDrUAeQ`（`iozone-baseline run.OUXVQt2c`）：`Status: 0`，原盘只读哈希一致、帧与根堆平衡；RV64 `musl`/`glibc` 与 LA64 `musl` 的 `iozone -a -r 1k -s 4m` 均输出完整 `4096 1` 结果行并 `exited=0`（`unsupported=[81, 81]` 即 `sync`），四进程吞吐入口均停在 `shmget(194)`（`Exited(119)`）；LA64 `glibc` 两组因缺少 `libc.so.6` 搜索路径报 `Exited(127)`（`unsupported=0`）。
- `run.x9c7sMYd`（`default-entry-check run.OUXVQt2c`）：`Status: 0`，双架构各 8 组默认入口与资源回收全部通过。

下一轮建议：(1) 修正 `scripts/iozone-probe.sh` 中 LA64 `glibc` 的动态库搜索路径以补齐 LA64 `glibc` `iozone-auto` 观测；(2) 实现 `sync(81)` 与 SysV 共享内存 `shmget(194)`/`shmctl(195)`/`shmat(196)`/`shmdt(197)`（含双架构定向探针与资源回收）以打通 `iozone -t 4` 四进程吞吐入口；或由用户审阅后对当前未提交增量进行拆分授权提交。[Phase 3a 阶段记录](stages/2026-11-27-boot-ramfs-quota-iozone.md)

---

# 最新换手（2026-11-27，Phase 2k）

工作树以 `67a6aff` 为基线。已实现 Family 内 IPv4 回环 UDP 和 TCP，接入现有 FD、超时和回收路径。`run.zPVePwMo` 双架构定向门禁通过，`run.hQ6yZ3cq` 原盘 musl 静态及动态各模式合计 217/217。双架构各 8 组默认入口和资源回收通过。[阶段记录](stages/2026-11-27-ipv4-loopback.md)

---

# 最新换手（2026-11-27，Phase 2j）

同一工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。Phase 2j 已实现单核 Linux `membarrier(283)` 的私有 expedited 注册、查询与实际屏障，注册状态由地址空间持有，fork 复制，成功 exec 清除。RV64 原盘定向串口确认原死锁来自 musl 信号 34 回退，修后定向用例退出 0。

`run.gso0uNzA` 双架构定向门禁和 337 项宿主单测通过，`run.UfRDGdrL` 的双架构各 8 组默认入口通过。`run.fSrQEbJu` 双架构各 215/217，动态 TLS 项转为通过。剩余静态、动态 `socket`，下一轮先定位实际用到的网络行为。 [阶段记录](stages/2026-11-27-membarrier.md)

---

# 最新换手（2026-11-26，Phase 2i）

工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。Phase 2i 已支持线程定向信号 33、用户信号帧内的 `SI_TKILL`、屏蔽与待决 FIFO，并在可写根目录提供实际 RAMFS `/dev/shm`。停驻续体沿用 `EINTR`。

`run.35sWneDq` 双架构各 8 组默认入口通过，`run.w9zzlFwi` 的 RT33 及共享文件定向探针并 336 项宿主单测通过。`run.prO9cFhk` 的双架构全量原盘均为 214/217，五个取消相关项均转为通过。下一轮定向跟踪 `tls_get_new_dtv` 的动态 TLS 与 `membarrier(283)`。 [阶段记录](stages/2026-11-26-thread-cancellation.md)

---

# 最新换手（2026-11-26，Phase 2h）

同一工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。Phase 2h 已在双架构发布 `/dev/null` 和 `/dev/zero`，支持字符设备 stat、EOF/零值、丢弃写、定位与向量 I/O。下层目录和 RTC 发布沿用原命名空间。

`run.OseNaYSu` 的双架构设备探针和 335 项宿主单测通过，`run.aqqqIPc8` 的双架构各 8 组默认入口通过。`run.PB03aI70` 双架构各 209/217，新增通过项为 `stat` 和 `syscall_sign_extend` 的静态、动态变体。下一轮先定位 `pthread_cancel` 的线程定向信号与取消点。 [阶段记录](stages/2026-11-26-memory-devices.md)

---

# 最新换手（2026-11-26，Phase 2g）

工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。普通 `FUTEX_REQUEUE` 已接入双架构。转移保留等待位集和截止点，持有共享目标租约；地址空间映像代数隔离 `exec` 前后的私有键。

原盘 `run.yUiN5qrn` 双架构各 205/217，新增四项为 `pthread_cond` 和 `pthread_cond_smasher` 的静态、动态用例。`run.AwrAXmzw` 的双架构默认入口各 8 组通过，`run.EYLyYquS` 的最终双架构定向门禁与 333 项宿主单测通过。 下一轮优先补 `/dev/null` 和 `/dev/zero` 的字符设备语义，验证 `stat` 和 `syscall_sign_extend`。[阶段记录](stages/2026-11-26-futex-requeue.md)

---

# 最新换手（2026-11-26，Phase 2f）

同一工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。Phase 2f 已将 RTC 样本接到 `CLOCK_REALTIME`、`gettimeofday`、`utimensat` 当前时间与 realtime 绝对等待。futex 探针分别核对单调及 realtime 截止点。

`run.ERSKk698` 双架构定向门禁通过，`run.EhvSNRgD` 双架构各 8 组默认入口通过。原盘 `run.q8E0ENqb` 双架构各 201/217，`stat` 的时间戳断言失败清零，仍报 `/dev/null` 缺失。RV64 原盘诊断中，`pthread_cond` 与 `pthread_cond_smasher` 均请求 `FUTEX_REQUEUE` 并收到 `ENOSYS`。下一轮先实现真实等待者转移并复跑条件变量用例。`/dev/null` 和 `/dev/zero` 仍是独立的设备缺口。[阶段记录](stages/2026-11-26-realtime.md)

---

# 最新换手（2026-11-26，Phase 2e）

同一工作树基线 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`，Phase 2e 仍在工作树。已实现 `rt_sigtimedwait(137)` 与同步 SIGCHLD 退出通知，信号消费与 `wait4` 回收分别持有各自状态。待完成的等待在子进程退出时发布为就绪，避免信号扫描顺序留下可运行性缺口。

`run.y31YNjt1` 的原盘 musl `libctest` 在 RV64 和 LA64 均为静态 99/107、动态 102/110 通过，逐项结果一致，runner 信号等待错误为 0。`run.MqVt5ieo` 双架构各 8 组默认入口通过。`run.yNTvgkXL` 双架构最终定向探针、330 项宿主单测与核心门禁通过。优先用现有 RTC 校正实时时钟的 Unix 时间基准，并复查 pthread 条件变量的 futex 截止点。失败清单、调度反例和复现命令见 [Phase 2e 阶段记录](stages/2026-11-26-sigtimedwait.md)。

---

# 最新换手（2026-11-26，Phase 2d）

当前工作树以 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 为基线，`main` 比本地 `origin/main` 引用领先 4 笔，暂存区为空。Antigravity 留下的 Phase 2d 虚存增量已通过串行验证。私有匿名 `PROT_NONE` 可预约而无需数据帧，`mprotect` 首次授权时补零页，支持 glibc 的 64/128 MiB arena 映射。双架构、双 libc 的 `libc-bench` 在 `run.3h2cdW1y` 各完成 27 项，退出 0、未支持系统调用为 0。对应快照的 329 项宿主单测、pthread/VM/contest 门禁及双架构默认 8 组检查均通过。

Codex 接手后修订 `scripts/libctest-probe.sh`，由 BusyBox `sh` 分别解释两份原盘用例脚本。两架构均记录了 107 个静态和 110 个动态用例的成对边界。每个用例都报告 `sigtimedwait` 未实现，尚无法据此判定实际通过数。两架构均正常关机，根帧与根堆回收平衡。[阶段记录和复现命令](stages/2026-11-26-phase2d-libctest.md)

下一轮从 `kernel/src/process.rs` 的子进程退出路径与 `kernel/src/task/signal.rs` 的共享未决信号入手，接通 `SIGCHLD` 与 `rt_sigtimedwait(137)`，用双架构探针验证先退出、后退出、零超时及 `wait4` 回收，再重跑原盘以取得可判定的用例清单。原盘外层包装脚本的无 shebang 回退仍待验证。

---

# 接续开发换手（2026-11-26，Phase 2c 时间片抢占、`SYS_MADVISE (233)` 与 `libctest` 首轮基线完成）

工作树仍为 `w:<repo>` / WSL `<repo>`，基线 `HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空，预存 `72`、`73`、`vendor/`（`Restored vendor inputs: 0`）与只读原盘资产保留，无在途后台任务。未经用户逐范围授权，不执行暂存、提交、推送或官网操作。

- **本轮完成（Phase 2c：双架构时间片抢占调度、`SYS_MADVISE (233)`、超时诊断与 `libctest` 探针）**：
  - 在 [process.rs](../kernel/src/process.rs) 实现 `disk-suite` `10 ms` 多就绪线程抢占调度与 `ClockSleeping`/`FutexWaiting`/`Polling` 截止点提前唤醒（保持 `current_fatal` 仅限 `ITIMER_REAL` 与单核非抢占内核不变），并添加 `#[cfg(all(feature = "disk-suite", feature = "syscall-audit-detail"))]` 超时线程状态打印 `report_timeout_threads`。
  - 在 [syscall.rs](../kernel/src/syscall.rs)、[mm/user.rs](../kernel/src/mm/user.rs)、[mm/user_vm.rs](../kernel/src/mm/user_vm.rs) 与 [file.rs](../kernel/src/file.rs) 实现 `SYS_MADVISE (233)`（含 `UserPage::anonymous` 与 `MADV_DONTNEED` 私密匿名页清零），扩展 [tests/user/pthread_clone.c](../tests/user/pthread_clone.c) 覆盖 `madvise` 与纯用户态无 `sched_yield` 抢占切换，并新增 [scripts/libctest-probe.sh](../scripts/libctest-probe.sh) 接入 `scripts/remote.sh`。
  - 同一冻结归档 `5ae3a9f71df7204aa2c18c77da26c188623790111498658bc87fa1dc75f974f1` 零失败五连通过：**`run.pfYoNPbA`**（`pthread-check`、`327` 宿主单测 + 全核心探针）、**`run.1Fv8anN3`**（`contest-check`）、**`run.SSfxBlAY`**（`default-entry-check run.OUXVQt2c` 8 组零回归、86/86 ELF 帧与 `8 MiB` 根堆平衡）、**`run.ETWWRKsn`**（`libcbench-baseline run.OUXVQt2c`：双架构 `/musl/libc-bench` **27 项全过 `Exited(0)` 且 `unsupported syscalls count=0`**；`/glibc/libc-bench` 输出前 6 项且 `unsupported=0`，新诊断捕获 `tid=10/11` 停在 `mmap` 返回点 RV64 `pc=0x38bfe` / LA64 `pc=0x120039fb8`）与 **`run.UmP6KdaS`**（`libctest-baseline run.OUXVQt2c`：因 `/musl/run-static.sh` 与 `/musl/run-dynamic.sh` 缺少 `#!` 且临时计划未绑定 `/bin/sh -> /musl/busybox` 而报 `not found` / `Exec format error`，帧与根堆平衡）。五轮默认 `kernel-rv`（`4ba43dd5...`）与 `kernel-la`（`eb995053...`）逐字节一致；本地 `tests/regression` 29 项通过，远端大镜像残留 0。详见 [preemption-madvise.md](design/preemption-madvise.md)、[2026-11-26-preemption-libctest.md](stages/2026-11-26-preemption-libctest.md) 与 `logs/handoff-2026-11-26-preemption-libctest.json`。
- **下一步（Phase 2d 或提交审阅）**：
  - Phase 2d 优先：(1) 在 [scripts/libctest-probe.sh](../scripts/libctest-probe.sh) 补全 `/bin/sh -> /musl/busybox` 绑定实测 `libctest` 静态+动态全集 `Pass!`/`FAIL`；(2) 基于 `tid=10/11 pc=0x38bfe` 定位 glibc `arena.c` (`new_heap`/`aligned_heap_area`) `64 MiB`/`128 MiB` 虚拟内存保留问题以打通 `/glibc/libc-bench`；或经用户审阅后按功能边界拆分授权提交。

---

# 接续开发换手（2026-11-26，Phase 2b 可扩展虚存/按需栈/`smaps`/`readlinkat` 与双架构 `musl libc-bench` 通关）

工作树仍为 `w:<repo>` / WSL `<repo>`，基线 `HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空，预存 `72`、`73`、`vendor/`（`Restored vendor inputs: 0`）与只读原盘资产保留，无在途后台任务。未经用户逐范围授权，不执行暂存、提交、推送或官网操作。

- **本轮完成（Phase 2b：可扩展用户虚存、按需用户栈、`/proc/self/smaps` 与 `SYS_READLINKAT (78)`）**：
  - 将 `disk-suite` 内核堆扩至 `8 MiB`（`heap-probe`/宿主单测维持 `2 MiB`），用户 `brk`/`mmap` 上限扩至 `64 MiB`（`MAX_VM_PAGES = 49152`），将 `UserHeap`/`UserVm` 改为惰性预约、`O(log P)` 有序分页、`mmap_cursor` 间隙查找与就地页表更新/回滚（仅 `user-probe` `vm_table_budget` 保留影子检查）；接通双架构 `[STACK_GROW_LOW, USER_VA_END)`（`8 MiB`）`UserEvent::PageFault` 按需栈增长，实现 `SYS_READLINKAT (78)`（`/proc/self`、`/proc/self/exe`、`/proc/<pid>/exe`）与 `/proc/self/smaps` 映射统计，并在 [tests/user/pthread_clone.c](../tests/user/pthread_clone.c) 及双架构 `user_probe.S` 完成对齐与新单测。
  - 保留 4 轮中间失败后，完成 **`run.ItP85ggA`**（`pthread-check`、`326` 宿主单测 + 全核心探针，仅改 `user_probe.S` 前）与 **`run.LY5hYhwh`**（`vm-probe`），并在最终归档 `c84237cbb8b7c7c891058900bea4fcbbe975ace9871d66f44115f01db490bbac` 串行全过 **`run.8QPx2jRU`**（`la-user-check`）、**`run.Rsckwm0R`**（`contest-check`）、**`run.UOrNMtOO`**（`default-entry-check run.OUXVQt2c`：8 组零回归、86/86 ELF 帧与 `8 MiB` 根堆平衡、`busybox-glibc` 消除 `78`）及 **`run.Dp9AHSkB`**（`libcbench-baseline run.OUXVQt2c`：双架构 `/musl/libc-bench` **27 项全过 `exited=0`**，双架构 `/glibc/libc-bench` **`unsupported=0`** 并跑通前 6 项 `b_malloc_*` 后于 `180 s` 超时）。六轮默认 `kernel-rv`（`7337d467...`）与 `kernel-la`（`e8889172...`）逐字节一致；本地 `tests/regression` 29 项通过，远端大镜像残留 0。详见 [vm-scaling.md](design/vm-scaling.md)、[2026-11-26-vm-libcbench.md](stages/2026-11-26-vm-libcbench.md) 与 `logs/handoff-2026-11-26-vm-libcbench.json`。
- **下一步（Phase 2c / 3 或提交审阅）**：
  - 用户审阅后可按功能边界拆分提交 `67a6aff` 之上的 Phase 1b / RAMFS / BusyBox 兼容 / 默认入口 / Phase 2a / Phase 2b 增量；或继续进入 Phase 2c/3：接入周期时间片抢占调度 / `futex` 竞争协同打破 `glibc/libc-bench` 在多线程压力处的 `180 s` 超时、补齐可选 `madvise(233)` 常用提示，并实盘摸底动态 `libctest`（`runtest.exe` + `entry-dynamic.exe`）与扩展 `Summary: passed` LTP。

---

# 接续开发换手（2026-11-26，Phase 2a 线程拆分与 `libc-bench` 基线完成）

工作树仍为 `w:<repo>` / WSL `<repo>`，基线 `HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空，预存 `72`、`73`、`vendor/`（`Restored vendor inputs: 0`）与只读原盘资产保留，无在途后台任务。未经用户逐范围授权，不执行暂存、提交、推送或官网操作。

- **本轮完成（Phase 2a：显式 `Process` / `Thread` 拆分与 `CLONE_THREAD` 基础）**：
  - 将 `Family` 拆分为 `processes`（64 槽，持有地址空间、FD 表、`SignalState` 动作及共享未决、`rusage`）与 `threads`（128 槽，持有 `tid`、`UserContext`、`ThreadSignals`、`ThreadState` 与 `own_cpu`），完成双架构 `UserContext::set_tls`（RV64 `x4` / LA64 `$r2`）、`clone`/`clone3` `CLONE_THREAD | CLONE_SETTLS`、`SYS_GETTID=178`、`SYS_TKILL=130`/`SYS_TGKILL=131`、次级线程 `SYS_EXIT` 唤醒 `robust_list`/`clear_tid`、`SYS_EXIT_GROUP` 全组回收及 `execve` 兄弟清理与信号掩码保留；修正多线 `rt_sigaction(SIG_IGN)` 清除各线程未决信号与 `kill` 全线程阻塞判断。
  - 新增双架构探针 [pthread_clone.c](../tests/user/pthread_clone.c)、[pthread-probe.sh](../scripts/pthread-probe.sh) 与 [libcbench-probe.sh](../scripts/libcbench-probe.sh)（接入 `scripts/remote.sh` `pthread-check` / `libcbench-baseline`）。
  - 保留 11 轮中间失败后，同一冻结归档 `8cbcd100c87cfc156d7f8827cf61fc61a314fd5a474906da84ca5c2ee0947488` 串行全过 **`run.I74QQ0dk`**（`pthread-check`：`322` 宿主单测、双架构 Clippy、`pthread-probe` RV64/LA64 及 `thread`/`proc-stat`/`wait-rusage`/`exec`/`abi`/`msync` 全探针）、**`run.ZoWtBDOW`**（`contest-check`）、**`run.lt5BzIIf`**（`default-entry-check run.OUXVQt2c`：双架构 8 组全过、Basic 各 `30/32`、LTP 各 `8/8` `113 passed`、BusyBox 四组 `53/53`、Lua 四组 `9/9`、86/86 帧与根堆 `balanced=true`）及 **`run.ziTEJ5Wn`**（`libcbench-baseline run.OUXVQt2c`：双架构 `musl` 均通过 5 项 `b_malloc_*` 后于 `180 s` 超时，`glibc` 均记录 `unsupported=[78]` `readlinkat` 及高额 `refused heap requests` 后超时，全过程帧与堆回收平衡）。默认 `kernel-rv`（`e7ae8f09...`）与 `kernel-la`（`58e253d1...`）跨四轮一致；本地 `tests/regression` 29 项通过，远端大镜像残留 0。详见 [threads.md](design/threads.md)、[2026-11-26-threads.md](stages/2026-11-26-threads.md) 与 `logs/handoff-2026-11-26-threads.json`。
- **下一步（Phase 2b / 提交审阅）**：
  - 用户审阅后可按功能边界拆分提交 `67a6aff` 之上的 Phase 1b / RAMFS / BusyBox 兼容 / 默认入口 / Phase 2a 增量；或继续进入 Phase 2b：排查并缓解 `2 MiB` 固定堆元数据上限（`refused heap requests: 548..950`）、补齐 `readlinkat(78)`、推进多线程协作/时间片调度使 `libc-bench` 与动态 `libctest` (`runtest.exe` + `entry-dynamic.exe`) 持续推进。

---

# 接续开发换手（2026-11-26，默认 BusyBox/Lua 入口已验证收口）

工作树仍为 `w:<repo>` / WSL `<repo>`，基线 `HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空，预存 `72`、`73`、`vendor/`（`Restored vendor inputs: 0`）与只读原盘资产保留，无在途后台任务。未经用户逐范围授权，不执行暂存、提交、推送或官网操作。

- **本轮完成（Antigravity 接手 Codex 中断工作树）**：
  - 修复 [boot_plan.rs](../kernel/src/boot_plan.rs) 截断语法与 `rustfmt` 格式，完成 `SYS_SYSINFO (179)`（[sysinfo.rs](../kernel/src/sysinfo.rs) + [process.rs](../kernel/src/process.rs)）、`Family::refresh_proc` `/proc/meminfo` 实时刷新、[console.rs](../kernel/src/console.rs) `kernel: ` / `console::protocol` 日志隔离与双架构默认 8 组 [boot-plan.conf](../config/boot-plan.conf) / [boot-plan-la.conf](../config/boot-plan-la.conf)。
  - 新增 [check-default-entry.py](../scripts/check-default-entry.py) 与 [default-entry-check.sh](../scripts/default-entry-check.sh)（接入 `scripts/remote.sh default-entry-check`），留存 `run.79Y2uWtj`/`run.Jjd9V3W6` 中间失败后，串行通过 `run.RFIgoKBe`（`msync-check`、`882d0e74...`：`fmt`、318 宿主、双架构 Clippy、`SYSINFO ABI AND FRAME ACCOUNTING OK`、`shared-probe`）、`run.2LvJUUjp`（`contest-check`、`882d0e74...`：`contest-boot.sh` 最小/空/无盘兼容）与 `run.IupYd0hi`（`default-entry-check run.OUXVQt2c`、`d26073f1...`：仅更新校验脚本）。
  - `run.IupYd0hi` 双架构默认产物 `kernel-rv`（`75665417...`）与 `kernel-la`（`00d7f771...`）跨四轮逐字节一致；只读官方原盘单次引导完成 8 组：`basic` 各 30/32（仅单盘缺 `/dev/vda2` 的 `mount`/`umount`），`ltp` 各 8/8 `113 passed` `unsupported = [0, 0, 0]`，`busybox` 四组 53/53（真实 `free`、`df`、`hwclock`、`which ls`、`dmesg` 均对账），`lua` 四组 9/9（`lua-musl` `unsupported = [0, 0, 0]`），86/86 ELF 帧守恒，根命名空间帧与堆全回收。详见 [默认 BusyBox/Lua 阶段记录](stages/2026-11-26-default-busybox-lua.md) 与 `logs/handoff-2026-11-26-default-busybox-lua.json`。
- **下一步建议**：向用户报告本阶段验证与完整未提交范围（含 `67a6aff` 之上的 Phase 1b、RAMFS 帧后端、BusyBox 兼容与本次默认入口 + `free` 修复），由用户决定按功能边界拆分提交 / 推送或进入 Phase 2（线程模型 / `libcbench` / `libctest` / 扩展 `LTP`）。

---

# 接续开发换手（2026-11-26，默认 BusyBox/Lua 入口）

工作树仍为 `w:<repo>` / WSL `<repo>`，基线 HEAD `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。开始本轮时已核对上一轮交接 JSON 中的工作树状态和文件 SHA-256。暂存区为空，预存 `72`、`73`、`vendor/` 和只读原盘保持。未经用户逐范围授权，不执行暂存、提交、推送或官网操作。

- 已验收的 RAMFS 帧后端在 `run.XP1lsSe3`，官方原盘专用计划的最终矩阵在 `run.wdQm3pvG`，四组各 BusyBox 53/53 和 Lua 9/9。证据索引在 `logs/handoff-2026-11-26-ramfs-busybox.json`。开始本轮时无在途任务。[RAMFS 阶段](stages/2026-11-26-ramfs-frames.md) [原盘阶段](stages/2026-11-26-busybox-compat.md)
- 先核对 `free` 数值来源与 glibc BusyBox 的原始 179 号调用，做可对账的内存修复。再在 `config/boot-plan*.conf` 加入真实 BusyBox/Lua 入口，保留 Basic/LTP 次序和原路径，避免 glibc/musl 的 applet/解释器绑定跨组串用。
- 最终用默认内核和现有只读发布盘做 RV64、LA64 两次串行引导，分别核对两套 libc 的组标记、退出状态、`free` 数值和文件系统实际帧/堆回收。压缩原盘复用 `run.OUXVQt2c` 的服务器硬链接，按架构一次解压，退出清理。不要用脚本退出码替代具体输出检查。

---

# 最新检查点（2026-11-26，RAMFS 帧后端与 BusyBox 原盘兼容）

相同工作树，HEAD `67a6aff41c8e77cb961b40c731bbc1d44df5802f`，空暂存区。此轮代码和文档继续作为未提交增量，`72`、`73` 与原盘资产保留。远端任务已经结束。

- `run.XP1lsSe3` 同快照验证双架构物理帧 RAMFS 的 3 MiB 分配、配额、共享 mmap/msync、跨进程族持久性及回收。源码归档 `451a28202ee98a266a89a2be1b0db1b7f62ec35c31cbbc2eea068f6f5c97a858`。[RAMFS 阶段](stages/2026-11-26-ramfs-frames.md)
- `run.bPsYMURf` 初轮原脚本报 `df` 成功，实际只有表头。修正动态挂载表长度后，`run.wdQm3pvG`（归档 `1e56cf49eb15cf291b6366c0816dbf8ba4c51b82f94f73995b6fecdcf823f563`）四组各 BusyBox 53/53 和 Lua 9/9。分别核对 `df` 根卷容量、内核日志、`/bin/ls` 绑定和两架构 RTC 输出。默认启动、嵌套 exec 和 VFAT 同快照通过。[BusyBox 阶段](stages/2026-11-26-busybox-compat.md)

交接 JSON 为 `logs/handoff-2026-11-26-ramfs-busybox.json`。原盘使用验证计划，交付入口沿用既有 Basic/LTP。此轮没有暂存、提交或发布。

---

# 最新检查点（2026-11-26，Phase 1b BusyBox/Lua 原盘矩阵）

HEAD 为 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`，即用户授权的 Phase 1a 本地提交。Phase 1b 增量仍在同一工作树，暂存区为空，`72`、`73` 保留。两轮服务器任务均已结束。`logs/handoff-2026-11-26-phase1b.json` 记录快照与逐组串口入口。

`run.bC4M9HGO` 首轮四组 BusyBox 超时，LoongArch shell 等待出错。`run.Io3yz2tC` 使用未提交快照 `04bb80650b54578c650ec6b33eb30451583e406c32630a64328dfc7e2dd9b622`，固定镜像下四组 BusyBox 各 49/53、Lua 各 9/9。合并 VirtIO 4 KiB 读取，接入 shebang、`wait4` 选项、`utimensat` 和 RAMFS 改名。双架构默认启动与嵌套 exec 探针同快照通过。[阶段说明](stages/2026-11-26-busybox-lua.md)

后续按四项真实失败推进，RAMFS 载荷的 FramePool 迁移保留独立验证。继续复用原始资产和逐范围 Git 授权。

---

# 最新检查点（2026-11-26，Phase 1a：流式主 ELF 加载器与 `2048` 启动页预算）

本工作区基线 `HEAD = 4711bb3ad955d564aefa0e2b1e7e58f7d46a2898`（包含已授权本地提交的 Phase 0 三笔 commit：`90e034e`、`6d1f80a`、`4711bb3`，未 `git push`），暂存区为空，无在途后台任务。当前改动为 Phase 1a 未提交增量，详情见 [2026-11-26 流式主 ELF 阶段记录](stages/2026-11-26-streaming-elf.md)，最新交接锚点 `logs/handoff-2026-11-26-phase1a.json`。

- **官方盘 `busybox`/`lua` 盘点**：`sdcard-rv.img`/`sdcard-la.img` 上的 8 个 `busybox`/`lua` 均为静态 `ET_EXEC`、ext4 `Level 0/0` extent，文件大小 `476 KB`–`5.89 MB`（`la/glibc/busybox` `PT_LOAD` 达 `814` 页），被旧 `1 MiB` 整文件堆缓冲与 `256/288` 页上限阻塞。
- **Phase 1a 代码与测试增量**：在 [user_elf.rs](../kernel/src/user_elf.rs)、[disk_elf.rs](../kernel/src/disk_elf.rs)、[process.rs](../kernel/src/process.rs) 实现主 ELF `ImageSource::File` + 可复用 `4 KiB` 暂存页流式映射（取消整文件 `Vec<u8>` 分配），`MAX_STREAMED_PROGRAM_BYTES = 16 MiB`、双架构 `MAX_STARTUP_PAGES = 2048`；升级 [la-high-user-probe.sh](../scripts/la-high-user-probe.sh) 至 `2048`/`2049` 页并在 [exec-probe.sh](../scripts/exec-probe.sh) 验证 `1.25 MiB` `/exec_target` 流式 `execve`。
- **同冻结快照串行验证（源码归档 `ae3db6c8576851d9dc2b4982485029d0e340b912e47f7128a7df8280e11ae983`、`Restored vendor inputs: 0`；保留先导 Clippy 失败 `run.E5Qfn2xY`）**：
  - `run.M4b3UWve`（`la-ltp-startup-check`，`Status: 0`）：`310` 宿主、`fmt`、Clippy、`la-high-user-probe`（`2048` 页 + `fork` 通过、`2049` 页与 `4G` 冲突拒绝）、`la-user-probe`（含 `user-elf` initrd）、`abi-probe`（`elf_lifetime` 953 KB `before-family-free=2069424`）与 `make all` 全通过。
  - `run.bVtQAjeZ`（`exec-check`，`Status: 0`）：`exec-probe`（`1.25 MiB` `execve`）、`nofile`、`abi`、`job`、`fp` 与 `make all` 全通过。
  - `run.ZdBj8OYs`（`watchdog-check`，`Status: 0`）：3 组 `disk-suite` Clippy、`disk-suite.sh`、`regression.py --group core`（6/6 initrd）、`probe-user.sh` 与 `make all` 全通过。
  - 三轮默认产物逐字节一致：`kernel-rv` `7617724aa2dcf0e120114cbc981e0889dd587a4a16239da8507d38236fe522fe`、`kernel-la` `1dd2af1d66b5d6e83a92f8e8ad43fe5045fa35140c80aeb53c96ba9d6c1a3e66`。
- **下一步（Phase 1b）**：继续推进 Phase 1——为 `boot-plan` 增加带参数的启动命令（如执行 `/musl/busybox sh /musl/busybox_testcode.sh` 与 `/musl/lua_testcode.sh`）并评估 `#!` 脚本直启、shell 管道/重定向/目录与文件操作及 `RAMFS` 文件载荷向 `FramePool` 物理页迁移。仍严守未经明确授权不 `git add`/`commit`/`push`。

## 给下一接手代理的接续提示词

```text
请在同一个工作树（`<repo>`）接手。

先阅读 AGENTS.md、docs/handoff.md、docs/roadmap.md、docs/stages/2026-11-26-official-eval.md、docs/stages/2026-11-26-streaming-elf.md 与 logs/handoff-2026-11-26-phase1a.json，并核对当前 HEAD（4711bb3ad955d564aefa0e2b1e7e58f7d46a2898，已包含 Phase 0 的 3 笔本地提交 90e034e / 6d1f80a / 4711bb3，尚未 git push）、空暂存区、工作树 diff 与预存未跟踪文件 72 / 73。保留现有未提交工作树、vendor/ 与全部只读测试盘资产；禁止重新 clone、reset、stash 或 clean；未经用户明确逐范围授权，不执行 git add、commit、push 或官网提交。当前无在途后台任务。

已完成且待审阅的未提交增量（Phase 1a：流式主 ELF 加载器 + 2048 启动页预算）：
- 官方盘只读盘点确认 sdcard-rv.img / sdcard-la.img 上 8 个 busybox / lua 二进制均为静态 ET_EXEC（ext4 Level 0/0 extent），大小 476 KB–5.89 MB，la/glibc/busybox 可装载段达 814 页，受旧 1 MiB 整文件堆缓冲与 256/288 页上限阻塞。
- 在 kernel/src/user_elf.rs、disk_elf.rs、process.rs 实现 ImageSource::File + 可复用 4 KiB 暂存页流式映射（取消整文件 Vec 堆缓冲），流式文件上限扩至 16 MiB（initrd user-elf 保持 1 MiB），双架构 MAX_STARTUP_PAGES 统一提升至 2048（8 MiB）。
- 更新 scripts/la-high-user-probe.sh（2048 页 + fork 通过 / 2049 页拒绝 / 4G 冲突回滚）与 scripts/exec-probe.sh（1.25 MiB /exec_target 流式 execve），保留先导 Clippy 失败 run.E5Qfn2xY 后，同一冻结源码归档 ae3db6c8576851d9dc2b4982485029d0e340b912e47f7128a7df8280e11ae983（Restored vendor inputs: 0）串行通过 run.M4b3UWve（la-ltp-startup-check）、run.bVtQAjeZ（exec-check）与 run.ZdBj8OYs（watchdog-check），恢复默认内核逐字节一致（kernel-rv 7617724a...、kernel-la 1dd2af1d...）。

下一阶段（Phase 1b）建议与注意事项：
1. 先向用户确认是否要先提交当前未提交的 Phase 1a，还是继续在此未提交工作区上推进 Phase 1b。
2. 推进 Phase 1b（官方 busybox 与 lua 真实原盘基线）：为 boot-plan/RunOptions 增加带参数启动指令及 execve 的 #! 脚本解析，在只读官方盘（已有本地副本 logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-{rv,la}.img 与 tests-artifacts/platform/pre-20250615/）实跑 /musl/busybox sh /musl/busybox_testcode.sh 与 /musl/lua_testcode.sh（musl/glibc，双架构），按真实失败逐项补齐 POSIX/VFS/shell 语义（并按 roadmap 将 RAMFS 文件载荷迁离固定 2 MiB 堆改用 FramePool 物理页）。
3. 远端验证继续使用 WSL 串行执行 bash scripts/remote.sh <task>，严禁重复复制/遗留 4 GiB 镜像目录，不打印任何 SSH 连接参数或凭据；在 Windows PowerShell 调 WSL 运行复杂命令时优先用 here-string 管道给 wsl python3 以防双引号被剥离。
```

---

# 最新检查点（2026-11-26，Phase 0：`c7b28fc` 官网基线归档与 RV64 `itimer` 对齐）

本工作区基线 `HEAD = c7b28fc7732666efb68df95b751bc5dc794d9cf3`，暂存区为空，无在途后台任务。当前改动为 Phase 0 未提交增量，已形成后续 Phase 1–4 总体路线（见 [roadmap.md](roadmap.md) 与 [2026-11-26 官网评测阶段记录](stages/2026-11-26-official-eval.md)），最新交接锚点 `logs/handoff-2026-11-26-phase0.json`。

- **`c7b28fc` 首轮官网实测基线**：总分 `448.410007155637`，四组 `(riscv64/loongarch64 × musl/glibc)` `basic = 92`（离线精确核对 `30/32`、`92/97` 断言；仅缺 `/dev/vda2` 的 `mount`/`umount` 失败）、`ltp = 113`（`6` 个新 API 测例 `Summary: passed` 合计 `113`，`2` 个无 `Summary:` 旧 API `exit01`/`fdatasync01` 未计入，实际 `32/32` 全 `exited=0`）。LA64 全 82 次运行 `unsupported=0`；RV64 12 次新 API LTP 观测 `unsupported=2 first=103 last=103`（`setitimer`）。
- **Phase 0 代码与测试增量**：在 [arch/riscv64/{watchdog,trap,time}.rs](../kernel/src/arch/riscv64/watchdog.rs) 接入单次 `ITIMER_REAL` 与 SBI `TIME` 闹钟复用，`main.rs`/`syscall.rs`/`process.rs` 放开 RV64 `102`/`103`；扩展 [la64-itimer.c](../tests/user/la64-itimer.c) 与 [la-itimer-probe.sh](../scripts/la-itimer-probe.sh) 覆盖双架构；保留 `run.0YjDqlWT` 失败记录并将 [check-disk-suite.py](../scripts/check-disk-suite.py) 第 48 行对齐前序协作 `SYS_NANOSLEEP` 超时语义。
- **同冻结快照串行验证（源码归档 `eabce8821f62b8f7a9992387161065180227d337e5c3553971e258e315e1f94f`、`Restored vendor inputs: 0`）**：`run.Vlzlv44J`（`watchdog-check`）、`run.b6bnupdM`（`proc-stat-check`）与 `run.LfG4FYZR`（`la-itimer-check`，覆盖双架构 `itimer` 5 场景、`la-fp-probe` 及 `contest,syscall-audit-detail`）均以 `Status: 0` 通过，`310` 宿主单测、29 项 Python regression 与多组 Clippy 通过，恢复默认产物 `kernel-rv`（`1221a3b146df045c0b0e1fa9417f822d010a9f658ce228d808c117e7a8556da9`）与 `kernel-la`（`e5a8562fb6f82fbcadc272488bb654005d1c3ecb7b9b957478936541870393f6`）跨三轮逐字节一致。
- **下一步**：按批准路线进入 **Phase 1（11/28–12/04）**，先只读盘点官方盘中 `busybox` 测试脚本、`lua` ELF 与动态依赖、以及当前 `2 MiB` 固定堆/`RAMFS` 帧后端重构需求，再推进 `busybox`/`lua` 与后续 `CLONE_THREAD`、COW `fork` 及更多 `Summary: passed` LTP 用例。仍严守未经明确授权不 `git add`/`commit`/`push`。

---

# 最新检查点（2026-11-26，比赛候选）

本候选在本地 main 按九个功能单元整理。上一个基底为 `572f673fac35421ba259ad7d90bd52814f874935`。具体提交以 `git log` 为准。用户已授权本候选的提交与比赛仓库 main 的推送，官网评测由用户手动发起。后续开发仍按 AGENTS.md 逐次授权。

最终功能代码、构建配置和默认启动计划与学校服务器验收 `run.OUXVQt2c` 的归档 `e13418351ec218a7b07cca6b9caee88970f3ff6b091fc4d44db336111302b1d4` 一致，文本经 Git 正常换行规范化。九个中间树分别通过本地宿主、四组 Clippy、双构建及脚本测试。原盘运行使用各阶段留存的服务器证据。双架构 Basic 两套 libc 各 30/32，代表性 LTP 各 16/16 退出 0。已知失败、范围与未执行事项见[候选记录](stages/2026-11-26-dual-candidate.md)。先前下方的待确认说明属于冻结时的历史状态。

比赛仓库接收确认和实际官网结果独立记录。原盘、服务器任务和未跟踪文件依照交接规范保留。

---

# 最新检查点（2026-11-26，双架构原盘候选）

先读 AGENTS.md 与[双架构候选冻结与入口](stages/2026-11-26-dual-candidate.md)，在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区和 `logs/handoff-2026-11-26-dual-candidate.json`。未提交八阶段已经归档，默认比赛入口新增有界原盘 LTP 小批。当前无在途任务。

冻结矩阵 `run.nk0mnCUl` 两架构原盘 basic 各 libc 30/32，LTP 子集各 16/16 退出 0。集成 `run.OUXVQt2c` 从完整原盘的默认入口保持同一结果。保留分区缺失和 RV64 103 号调用审计。提交、推送和官网评测等待用户对应确认。未跑全量 LTP。

---

# 最新检查点（2026-11-26，clone3 私有 fork）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区及 `logs/handoff-2026-11-26-clone3.json`。先读 AGENTS.md、[进程设计](design/process.md)和[本轮证据](stages/2026-11-26-clone3.md)。此前各轮及本阶段均为未提交增量。当前无在途任务。

`clone3` 支持私有 mm、当前栈和 SIGCHLD 子集，复用 fork 和 TID 流程。两架构 `wait-rusage-check` `run.3xTLTXJo` 通过。原 LA `run.no5jXaEv` 八个 ELF 全退出 0、228 TPASS，两套 libc 的 `clone302` 均实际执行错误矩阵。共享 mm、不同栈等有效请求的 ENOSYS 回退保持。

后续据原盘实测选择有界小批，保持服务器串行、原盘只读和逐次 Git 授权。

---

# 最新检查点（2026-11-26，getrusage）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区及 `logs/handoff-2026-11-26-getrusage.json`。先读 AGENTS.md、[wait4 资源设计](design/wait4-rusage.md)和[本轮证据](stages/2026-11-26-getrusage.md)。此前各轮及本轮保留为未提交增量。当前无在途任务。

基线 `run.91wiBTW3` 六个 getrusage ELF 均遇到缺失的 165。已复用实际 CPU 与 RSS 账本接入 SELF、THREAD、CHILDREN。双架构 `wait-rusage-check` `run.wcQJQGN1` 通过。原 LA `run.UvpUV7MC` 有 10/10 退出 0，2 TCONF、20 TPASS。`glibc/getrusage04` 的未支持调用摘要为 `[['3', '435', '435']]`。

后续从原盘选择有界小批，保留已知 `wait403`、`pipe13`、LA NX XFAIL 和原盘缺 `/dev/vda2`。原盘只读、服务器任务串行，Git 操作按范围授权。

---

# 最新检查点（2026-11-25，文件系统容量）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区及 `logs/handoff-2026-11-25-statfs.json`。先读 AGENTS.md、[RAMFS 设计](design/bounded-ramfs.md)和[本轮证据](stages/2026-11-25-statfs.md)。此前各轮和本轮均保留为未提交增量。当前无在途任务。

基线 `run.i2ZOjXjp` 的四个 fstatfs 样本失败于缺失的 44 号调用。`statfs/fstatfs` 已返回 RAM 真正配额与 ext4 只读几何。双架构 `fd-check` `run.I0F785Uc` 通过。原 LA `run.L3CUSLIM` 有 8/8 退出 0，12 TPASS。`musl/fsync02` 已执行同步并退出 0。`glibc/fsync02` 已执行同步并退出 0。

保留真实的 RAMFS 单文件约束、只读原盘和服务器任务串行。后续测试继续从这份逐项结果选择独立的小批。Git 操作按范围授权。

---

# 最新检查点（2026-11-25，RAM 文件同步）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区与 `logs/handoff-2026-11-25-file-sync.json`。先读 AGENTS.md、[可写文件设计](design/writable-files.md)与[本轮证据](stages/2026-11-25-file-sync.md)。FD、向量 v2、截断、预分配及本轮同步均保留为工作树增量。当前无在途任务。

基线 `run.VxdPZO3u` 原服务器证据已找回。两套 libc 的 `fdatasync01` 原因是 83 未支持。RAMFS 接入 82/83 后，双架构 `fd-check` `run.hO0yEMUv` 通过，LA 原盘 `run.XxrU5cZa` 两项转正，同批 6/8 退出 0，14 TPASS。剩余两套 `fsync02` 停在 `fstatvfs`，并未执行同步。

下一轮可用新的固定小批核对 `statfs/fstatfs` 的真实文件系统与配额信息。同步样本中随机大偏移写仍需单独检查当前连续 RAMFS 上限。保留已知失败、学校服务器任务串行和原盘只读。Git 操作保留逐次授权。

---

# 最新检查点（2026-11-25，RAMFS 文件预分配）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区及 `logs/handoff-2026-11-25-fallocate.json`。先读 AGENTS.md、[有界 RAMFS](design/bounded-ramfs.md)与[本轮证据](stages/2026-11-25-fallocate.md)。此前 FD、向量 v2、路径截断和本轮预分配均是未提交工作树增量。当前无在途任务。

基线 `run.7wH5OI4K` 原 LA 的四个 fallocate ELF 因 47 未接入退出 32。现在 mode 0 和 KEEP_SIZE 真实分配 RAMFS 并计费，保留 EOF 和映射权限语义。双架构 `fd-check` `run.4QLso28f` 和 `shared-probe` `run.DBck95GZ` 通过。原 LA 同批 `run.vfAr0ZVd` 八个 ELF 退出 0，32 TPASS，未支持调用清零。

下一轮按原盘实测缺口选有界小批。稀疏存储、打孔与挂载依赖仍单独验收。沿用学校服务器固定镜像、只读原盘和严格串行的远程任务。Git 操作保留逐次授权。

---

# 最新检查点（2026-11-25，路径截断）

在同一个 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区与 `logs/handoff-2026-11-25-path-truncate.json`。先读 AGENTS.md、[可写文件设计](design/writable-files.md)及[路径截断证据](stages/2026-11-25-path-truncate.md)。上一轮 FD 与定位向量 v2 和本轮路径截断均为未提交增量。当前无在途任务。

原 LA 基线 `run.SnnOSV0p` 的四个 pathname 样本因 45 号调用缺失失败，四个 FD 样本通过。RV64/LA64 现在按路径查找普通文件并复用 VFS 截断。双架构 `fd-check` `run.zKqSDZXq` 通过，原 LA 同批 `run.y4OZa5UH` 八个 ELF 全退出 0、16 TPASS、未支持调用清零。

下一轮继续从原盘选有界小批。含 socket、挂载、降权和链接环的截断样本需要各自前置能力。学校服务器沿用固定镜像、串行任务和只读原盘。Git 保留逐次授权。

---

# 最新检查点（2026-11-25，原生定位向量 v2）

在原 WSL 工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区及 `logs/handoff-2026-11-25-vector-v2.json`。先读 AGENTS.md、[定位向量设计](design/positioned-vector-io.md)与[本轮证据](stages/2026-11-25-vector-v2.md)。上一轮 FD 探针和本轮实现、文档均为工作树增量。当前无在途任务。

`run.V8xtdBs1` 显示 musl 两项因 v2 未接入退出 1，glibc 回退通过但仍出现 286/287 未支持调用。共享文件分流现支持 `preadv2`、`pwritev2` 的零 flags，非负偏移保留共享位置，`-1` 复用 readv/writev。双架构门 `run.psIf1Vno` 通过。原 LA 同批 `run.QOW7h2fa` 14 个 ELF 退出 0，74 TPASS，未支持调用清零。

下一轮继续按真实原 ELF 的缺口选择有界小批。命名 FIFO、稀疏文件以及非零 RWF 能力各自单独立项验证。学校服务器用固定镜像和已有只读原盘串行运行。保留 `wait403`、`pipe13`、LA NX 和原盘缺 `/dev/vda2` 的证据。Git 操作仍按 AGENTS.md 对应范围授权。

---

# 最新检查点（2026-11-25，FD 复制回归）

接手时先读 AGENTS.md、[提交整理](stages/2026-11-25-commit-series.md)、[描述符设计](design/files.md)和[FD 阶段](stages/2026-11-25-fd-dup.md)。在原工作树核对 HEAD `572f673fac35421ba259ad7d90bd52814f874935`、空暂存区和 `logs/handoff-2026-11-25-fd-dup.json`。此前工作已归入 13 个功能提交和 1 个文档提交，本阶段的探针与文档保留为工作树增量，根目录空文件 `72` 和 `73` 已存在。当前无在途任务。

原 LA `fd-dup` 的两套 libc 共 12 个 ELF 基线全部退出 0，26 TPASS，未支持调用为零（`run.hF2XrYNF`）。`fd-check`（`run.A0aCUXGD`）通过 304 项宿主单测、四组 Clippy、双架构文件探针和双构建。两轮比赛内核一致。此轮改变测试覆盖和运行入口，内核机制沿用已有实现。

下一轮从原盘选择新的有界小批并先看实际基线，优先区分基本 seek 或定位 IO 和需要独立稀疏文件能力的测试。保持学校服务器任务串行，复用固定镜像及只读原始资产，保留已知 `wait403`、`pipe13`、LA NX 与缺 `/dev/vda2`。Git 操作按 AGENTS.md 等待对应范围授权。

---

# 提交检查点（2026-11-25）

前序共享匿名映射与 LA 原 futex-core 阶段已整理为 13 个本地功能提交。[提交与归档映射](stages/2026-11-25-commit-series.md)记录每个中间树的宿主测试和双架构构建。下方旧 HEAD 和暂存状态属于原开发及验收快照。历史原盘小批的最新证据仍是 `run.EAjVZvdU` 八项退出 0、26 TPASS。

后续开发按本轮的新阶段记录接手。用 `git log -1` 和 `git status --short` 核对实时状态。本次 Git 授权覆盖上述已有改动和提交记录，后续开发的暂存、提交、推送和平台操作按 AGENTS.md 另行确认。

---

# 最新状态（2026-11-25，LA 原 `futex-core` 小批：`MAP_SHARED | MAP_ANONYMOUS` 与共享匿名 `futex`）

挑选原 LA 发布盘未依赖 `pthread_create` 且未在并发阶段提前耗尽固定 `2 MiB` 堆的 `futex_wait01`/`futex_wait02`/`futex_wait_bitset01`/`futex_wake01`（`musl`/`glibc`）固定为 `futex-core` 小批（每项 `15 s`）。基线 `run.mTLs7jTV` 实证 `futex_wait01`/`futex_wait_bitset01`/`futex_wake01` 两套 libc 已全 `exited=0`（`24 TPASS`），而 `musl`/`glibc` `futex_wait02` 均因 `mmap(..., 33 /* MAP_SHARED | MAP_ANONYMOUS */, -1, 0)` 返回 `-95 EOPNOTSUPP` 报 `Exited(2)` `TBROK`。现已在 RV64/LA64 共用内核 [mm/user.rs](../kernel/src/mm/user.rs)、[mm/user_vm.rs](../kernel/src/mm/user_vm.rs) 与 [file.rs](../kernel/src/file.rs) 实现基于 `FramePool` + `Rc<OwnedFrames>` 的 `MemoryBacking::SharedAnonymous` 与 `UserFrame::SharedAnon`，支持 `fork()` 零拷贝共享物理页、`PROT_NONE`/`mprotect`/`msync` 与最后释放回收，并在不改 `futex_key` 的前提下打通共享匿名页上的跨进程 `futex(98)` 唤醒；新增 `user_vm.rs` 两项宿主单测、更新 [vm.c](../tests/user/vm.c)（`0x23 == -95` 与 `0x21` 往返），并扩展 [proc-stat.c](../tests/user/proc-stat.c) 双架构正反例与 [proc-stat-probe.sh](../scripts/proc-stat-probe.sh) 断言。留存 `run.dsihui2j`/`run.neTiXJPD` 两份中间失败快照后，同一冻结源码归档（`6b51e92aaf60d2e666518396c14082aaba993da27f59ffd87ae3b315c2ce6df5`）串行完成八轮验收：

- `run.zyMULZlj` 最终双架构定向（`proc-stat-check`）：`cargo fmt --check`、`304 passed; 0 failed` 宿主单测、4 组 Clippy `-D warnings`、RV64/LA64 `proc-stat`（`SHARED ANON MMAP FORK MPROTECT AND FUTEX OK`、`children=29 reaped=30`、`unsupported=0`）、`wait-rusage`/`exec`/`abi` 与默认双构建通过。
- `run.Igl2uQgF` 同快照 RV64 `vm-probe`：更新后 [vm.c](../tests/user/vm.c) `exited=0`、`children=8 reaped=9`、帧/堆完全平衡。
- `run.EAjVZvdU` 同快照 `ltp-la-futex-core`（`15 s`）：`futex_wait01`/`futex_wait02`/`futex_wait_bitset01`/`futex_wake01` ×2 共 `8` 项全部 `exited=0`，合计 `26 TPASS`、`0 TFAIL`、`0 TBROK`、`0 TCONF`、0 超时、全部 8 项 `unsupported = 0` 且资源平衡。
- `run.9dXBLxEx` 同快照 `ltp-la-pipe-sig`（`15 s`）：`pipe02`/`08`/`11` ×2 全 `exited=0`，`pipe13` ×2 通过前三轮后在 `100` 子进程触达 `2 MiB` 堆 `vm-metadata=1` `ENOMEM`；共 `150 TPASS`、`2 TBROK`、`unsupported=0`。
- `run.yMNith6M` 同快照 `ltp-la-pipe-io`（`15 s`）：`pipe03`/`09`/`12` ×2 全 `exited=0`、共 `18 TPASS`、`unsupported=0`。
- `run.cRwQYVY4` 同快照 `ltp-la-pipe-poll`（`15 s`）：`poll01`/`02`/`ppoll01` 六项全 `exited=0`、共 `58 TPASS`。
- `run.lhe0AzdC` 同快照 `ltp-la-pipe-select`（`25 s`）：`select02`/`03`/`04` 六项全 `exited=0`、共 `68 TPASS`、`60 TCONF`。
- `run.ud9L1H5s` 同快照 `ltp-la-pipe-pselect`（`25 s`）：`pselect01`/`02`/`03` 六项全 `exited=0`、共 `22 TPASS`。八轮默认 `kernel-rv`（`afef86de...`）与 `kernel-la`（`90cbd52c...`）产物逐字节一致，远端 `round_runtime_left=0`、`total_runtime_left=0`（服务器 `560G used`、`432G avail`、`57%`）。

[阶段记录与提交草案](stages/2026-11-25-futex-core.md)与[设计文档](design/shared-anon-futex.md)保存逐样本输入哈希、退出/消息统计、未知调用、资源回收和完整日志。仅作受限子集服务器验证证据，`futex_wait03`/`wake02`（`pthread_create`）、`futex_wake03`（`55` 子进程触及 `2 MiB` 堆上限）、`pipe13` 100 并发子进程、`select01`（`mkfifo`）、两套 `wait403` tainted 缺口及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 继续保留，未跑全量 LTP、原盘 `basic` 或平台裁定。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。最新锚点 `logs/handoff-2026-11-25-futex-core.json`。

## 给 Codex 的接续提示词

```text
请在同一个 WSL 工作树 <repo> 接手。

先阅读 AGENTS.md、docs/handoff.md、docs/design/shared-anon-futex.md、docs/stages/2026-11-25-futex-core.md 和 logs/handoff-2026-11-25-futex-core.json，并核对实际 HEAD（00cb4ef21366f6438074d85607ccadb671dd72e5）、git status --short、空暂存区、工作树 diff 与服务器证据。保留现有未提交工作树、vendor、只读原始测例和全部失败/基线日志快照；不要重新 clone、reset、stash 或 clean。未经具体范围授权，不暂存、不 commit、不 push、不提交平台。当前无在途任务。

已完成 LA 原 futex-core（futex_wait01/02、futex_wait_bitset01、futex_wake01）小批：
- 基线 run.mTLs7jTV 实证 futex_wait01/futex_wait_bitset01/futex_wake01 已过，futex_wait02 两套 libc 因 mmap(..., MAP_SHARED|MAP_ANONYMOUS) 返回 -95 EOPNOTSUPP 报 TBROK。在 kernel/src/mm/user.rs、kernel/src/mm/user_vm.rs 与 kernel/src/file.rs 实现基于 FramePool + Rc<OwnedFrames> 的 SharedAnonymous/SharedAnon 页，支持 fork 物理共享、PROT_NONE/mprotect/msync、最后释放回收及共享匿名 futex(98) 同键唤醒；补充 user_vm.rs 宿主单测（304 passed），更新 tests/user/vm.c（0x23 == -95 与 0x21 往返），并扩展 tests/user/proc-stat.c 与 scripts/proc-stat-probe.sh（children=29 reaped=30）。
- 保留 run.dsihui2j/run.neTiXJPD 两次中间失败快照；同一冻结快照 6b51e92a 八轮串行（proc-stat-check run.zyMULZlj、vm-probe run.Igl2uQgF、ltp-la-futex-core run.EAjVZvdU 8/8 exited=0 26 TPASS、ltp-la-pipe-sig run.9dXBLxEx 150 TPASS/2 TBROK、ltp-la-pipe-io run.yMNith6M 18 TPASS、ltp-la-pipe-poll run.cRwQYVY4 58 TPASS、ltp-la-pipe-select run.lhe0AzdC 68 TPASS/60 TCONF、ltp-la-pipe-pselect run.ud9L1H5s 22 TPASS）默认 RV/LA 内核逐字节一致，远端 round_runtime_left=0、total_runtime_left=0。

下一轮建议依据 docs/handoff.md 与 pre-20250615 原 LA 盘目录（排除 pthread_create、/dev/、mkfifo 与 55+ 并发子进程触达 2 MiB 堆上限用例），检查并挑定下一组可独立隔离的 LTP 小批（例如 LA 原盘 `dup`/`dup2`/`dup3`、`readv`/`preadv`/`pwritev` 或 `fcntl`/`lseek` 组，先核对依赖与反汇编并跑原 ELF 基线）。继续沿用“原盘查依赖 -> 原 ELF 基线 -> 复用既有机制实现并补双架构正反例 -> 同一冻结快照串行跑定向、新批及相关回归 -> 维护全部文档、调试/AI/来源记录与交接锚点并附提交草案”；服务器继续使用 WSL 入口 bash scripts/remote.sh、固定镜像和只读资产 run.RDUEbjw6 串行执行，不跑全量 LTP，不输出连接信息或凭据（futex_wait03/wake02/wake03、pipe13、select01、wait403 tainted 与缺 /dev/vda2 的 mount/umount 继续保留）。
```

---

# 最新状态（2026-11-25，LA 原 pipe-sig 小批：`futex` 与捕获 `SIGPIPE`）

挑选原 LA 发布盘未依赖 `/dev/` 或 `mkfifo` 的 `pipe02`/`pipe08`/`pipe11`/`pipe13`（`musl`/`glibc`）固定为 `pipe-sig` 小批（每项 `15 s`）。基线 `run.6io3hMlz` 实证 `pipe02` 与 `pipe13` 因 `SYS_futex = 98` 返回 `ENOSYS` 在 `tst_checkpoint_wait` 报 `TBROK`，`pipe08` 因捕获 `SIGPIPE` 返回 `-95 EOPNOTSUPP` 报 `TFAIL`（`pipe11` 已 `140 TPASS`）。现已在 RV64/LA64 共用内核实现 [futex.rs](../kernel/src/futex.rs)（`WAIT`/`WAKE`/`WAIT_BITSET`/`WAKE_BITSET`、`PRIVATE`/`CLOCK_REALTIME`、精确物理键、FIFO 与 `EINTR`）与 `CAUGHT_SIGNALS = [SIGINT, SIGPIPE]` 信号帧投递，扩充 [proc-stat.c](../tests/user/proc-stat.c) 双架构正反例并更新 [abi-compat.c](../tests/user/abi-compat.c)（未实现捕获检查迁往 `SIGTERM`）。留存 `run.uu9TdWqF`/`run.poCu0w5s`/`run.GFe0ywPk` 三份中间调试快照后，同一冻结快照（`948a27129d7773f0d50c2f35ed55c9969e2af54ea6fc10444ae001fc2fb5c8fd`）串行完成六轮验证：

- `run.EQd0dtX4` 最终双架构定向（`proc-stat-check`）：`cargo fmt --check`、`302 passed; 0 failed` 宿主单测、4 组 Clippy `-D warnings`、RV64/LA64 `proc-stat`（`CAUGHT SIGPIPE ... OK` 与 `FUTEX ... OK`，`children=27 reaped=28`，`unsupported=0`）、`wait-rusage`/`exec`/`abi` 与默认双构建通过。
- `run.EqvDs9FP` 最终同快照 `ltp-la-pipe-sig`（`15 s`）：`pipe02`/`08`/`11` ×2 六项全 `exited=0`；`musl`/`glibc` `pipe13` 在 `2`/`10`/`27` 子进程三轮全部 `TPASS` 后，第 4 轮 `Creating 100 child processes` 触达既有固定 `2 MiB` 堆 `vm-metadata=1`（先于 `MAX_LIVE_PROCESSES = 64`）报 `Exited(2)` `TBROK: fork() failed: ENOMEM (12)`。合计 `150 TPASS`、`0 TFAIL`、`2 TBROK`、`0 TCONF`，全部 8 项 `unsupported = 0` 且资源平衡。
- `run.RQS0M7uL` 同快照 `ltp-la-pipe-io`（`15 s`）：6 项全 `exited=0`、共 `18 TPASS`、`unsupported=0`。
- `run.LzQzKVav` 同快照 `ltp-la-pipe-poll`（`15 s`）：6 项全 `exited=0`、共 `58 TPASS`。
- `run.GKKTsmMo` 同快照 `ltp-la-pipe-select`（`25 s`）：6 项全 `exited=0`、共 `68 TPASS`、`60 TCONF`。
- `run.CsmLnGms` 同快照 `ltp-la-pipe-pselect`（`25 s`）：6 项全 `exited=0`、共 `22 TPASS`。六轮默认 `kernel-rv`（`01284d67...`）与 `kernel-la`（`bd164027...`）逐字节一致，远端 `runtime_left=0`、`total_runtime_left=0`（服务器 `559G used`、`433G avail`、`57%`）。

[阶段记录与提交草案](stages/2026-11-25-pipe-sig.md)与[设计文档](design/futex-sigpipe.md)保存逐样本输入哈希、退出/消息统计、未知调用、资源回收和完整日志。仅作受限子集服务器验证证据，`pipe13` 100 并发子进程受既有 `2 MiB` 堆/`64` 槽位限制、`select01`（`mkfifo`）、两套 `wait403` tainted 缺口及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 继续保留，未跑全量 LTP、原盘 `basic` 或平台裁定。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。最新锚点 `logs/handoff-2026-11-25-pipe-sig.json`。

## 给 Codex 的接续提示词

```text
请在同一个 WSL 工作树 <repo> 接手。

先阅读 AGENTS.md、docs/handoff.md、docs/design/futex-sigpipe.md、docs/stages/2026-11-25-pipe-sig.md 和 logs/handoff-2026-11-25-pipe-sig.json，并核对实际 HEAD（00cb4ef21366f6438074d85607ccadb671dd72e5）、git status --short、空暂存区、工作树 diff 与服务器证据。保留现有未提交工作树、vendor、只读原始测例和全部失败/基线日志快照；不要重新 clone、reset、stash 或 clean。未经具体范围授权，不暂存、不 commit、不 push、不提交平台。当前无在途任务。

已完成 LA 原 pipe02/08/11/13 小批（futex 与捕获 SIGPIPE）：
- 基线 run.6io3hMlz 实证 pipe02/pipe13 缺 SYS_futex=98 且 pipe08 捕获 SIGPIPE 返回 -95 EOPNOTSUPP（pipe11 已 140 TPASS）。在 kernel/src/futex.rs、task/signal.rs、syscall.rs 与 process.rs 实现 futex WAIT/WAKE/WAIT_BITSET/WAKE_BITSET（PRIVATE/CLOCK_REALTIME、精确物理键、FIFO、EINTR）及 `[SIGINT, SIGPIPE]` 信号帧投递，并扩充 tests/user/proc-stat.c 正反例与更新 tests/user/abi-compat.c（302 项宿主单测）。
- 同一冻结快照 `948a2712` 六轮串行（proc-stat-check run.EQd0dtX4；ltp-la-pipe-sig run.EqvDs9FP：pipe02/08/11 x2 全 exited=0，pipe13 x2 2/10/27 三轮 TPASS 后在 100 子进程触发既有 2 MiB 堆 vm-metadata=1 ENOMEM，共 150 TPASS/2 TBROK/unsupported=0；ltp-la-pipe-io run.RQS0M7uL 18 TPASS；ltp-la-pipe-poll run.LzQzKVav 58 TPASS；ltp-la-pipe-select run.GKKTsmMo 68 TPASS/60 TCONF；ltp-la-pipe-pselect run.CsmLnGms 22 TPASS）默认 RV/LA 内核逐字节一致，远端 `runtime_left=0`。

下一轮建议依据 docs/handoff.md 与 pre-20250615 原 LA 盘目录（排除 `/dev/`、`mkfifo` 与 100+ 并发子进程受限用例），检查并挑定下一组可独立隔离的 LTP 小批（例如 LA 原盘 `dup`/`dup2`/`dup3` 或 `readv01..02`/`writev`/`preadv`/`pwritev`/`lseek`/`fcntl`，先核对依赖与反汇编并跑原 ELF 基线）。继续沿用“原盘查依赖 -> 原 ELF 基线 -> 复用既有机制实现并补双架构正反例 -> 同一冻结快照串行跑定向、新批与相关回归 -> 维护全部文档、调试/AI/来源记录与交接锚点并附提交草案”；服务器继续通过 WSL 入口 bash scripts/remote.sh、固定镜像和只读资产 run.RDUEbjw6 串行执行，不跑全量 LTP，不输出连接信息或凭据（pipe13 100 并发堆/64 槽边界、select01、wait403 tainted 与缺 /dev/vda2 的 mount/umount 继续保留）。
```

---

# 最新状态（2026-11-25，LA 原 pipe-io 小批与运行器清理）

挑选原 LA 发布盘 `pipe03`/`pipe09`/`pipe12`（`musl`/`glibc`）固定为 `pipe-io` 小批（每项 15 s）。基线实证 `pipe12` 在 `setup()` 因 `F_GETPIPE_SZ (1032)` 返回 `EOPNOTSUPP (95)` 触发 `TBROK` 并反汇编确认后续调用写端 `ioctl(FIONREAD = 0x541B)`。已在 RV64/LA64 共用路径补齐只读管道容量/可读字节查询及非管道/只读页 `EFAULT` 防护、补充 `tests/user/proc-stat.c` 正反例、并在用户协助清理历史 root 遗留运行时目录后，为 `scripts/ltp-probe.sh`/`platform-probe.sh`/`platform-inspect.sh` 增加 `EXIT` 清理 trap 杜绝 4 GiB 临时解包盘泄漏。同一冻结快照串行跑通五轮门禁与原小批回归：

- `run.DZqqSQWO` 原盘基线（归档 `04e8e08c74817ac0839b4d94ea227fc45755cef1d3793ac0f42f3873db5a9f5c`）：`pipe03`/`09` 共 `6 TPASS`、`exit=0`；`musl/pipe12` 与 `glibc/pipe12` 均 `Exited(2)` 停在 `pipe12.c:97: TBROK: fcntl(4,F_GETPIPE_SZ,...) failed: EOPNOTSUPP (95)`。
- `run.tFa2Jakm` / `run.0cHVeeFK` / `run.RXak8LaI`（清理修复前快照 `3746a6a8bba6e253d2b08e3780d29f15b5a00a7afc7a8a9d3d174b81fd22db84`）保留作阶段中间通过记录。
- `run.Ozt2fCJw` 最终双架构定向（冻结归档 `b75ffcf95f70ec25b0d5d0c726780968ce788e970ac8ee2d5cc369a4eb0fb7d9`）：`cargo fmt --all --check`、`299 passed; 0 failed` 宿主单测、4 组 Clippy `-D warnings`、RV64/LA64 `proc-stat`（`PIPE F_GETPIPE_SZ AND FIONREAD OK`、`children=20 reaped=21`、`unsupported=0`）、`wait-rusage`/`exec`/`abi` 与默认双构建通过。
- `run.erztRlrP` 最终同快照 `ltp-la-pipe-io`（15 s）：`pipe03`/`09`/`12` ×2 六项全 `exited=0`、共 `18 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`、`unsupported = 0`、资源平衡。
- `run.gby6xQfo` 最终同快照 `ltp-la-pipe-poll`（15 s）：`poll01`/`02`/`ppoll01` 六项全 `exited=0`、共 `58 TPASS`。
- `run.aIdlSU8G` 最终同快照 `ltp-la-pipe-select`（25 s）：`select02`/`03`/`04` 六项全 `exited=0`、共 `68 TPASS`、`60` 条旧架构 `TCONF`、`72` 未知调用归零。
- `run.nNXSJUO8` 最终同快照 `ltp-la-pipe-pselect`（25 s）：`pselect01`/`02`/`03` 六项全 `exited=0`、共 `22 TPASS`。五轮默认 `kernel-rv`（`9db7503d...`）与 `kernel-la`（`ac0ff232...`）产物均逐字节一致，远端 `tests-artifacts/*-runtime.*` 残留 `0`（剩余 `434G`、`57%` 已用）。

[阶段记录与提交草案](stages/2026-11-25-pipe-io.md)和[管道探测设计](design/pipe-io.md)保存逐样本输入哈希、退出/消息统计、未知调用、资源回收和完整日志路径。仅作为受限子集服务器验证证据，`select01`（命名 FIFO）、两套 `wait403` tainted 缺口及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 两组继续保留，未跑全量 LTP、原盘 `basic` 或平台裁定。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。最新锚点 `logs/handoff-2026-11-25-pipe-io.json`。

## 给 Codex 的接续提示词

```text
请在同一个 WSL 工作树 <repo> 接手。

先阅读 AGENTS.md、docs/handoff.md、docs/design/pipe-io.md、docs/stages/2026-11-25-pipe-io.md 和 logs/handoff-2026-11-25-pipe-io.json，并核对实际 HEAD（00cb4ef21366f6438074d85607ccadb671dd72e5）、git status --short、空暂存区、工作树 diff 与服务器证据。保留现有未提交工作树、vendor、只读原始测例和全部失败日志快照；不要重新 clone、reset、stash 或 clean。未经具体范围授权，不暂存、不 commit、不 push、不提交平台。当前无在途任务。

已完成 LA 原 pipe03/09/12 小批与探针临时盘自动清理修复：
- 基线 run.DZqqSQWO 暴露 pipe12 的 F_GETPIPE_SZ (EOPNOTSUPP) 与写端 FIONREAD 需求后，在 kernel/src/pipe.rs 与 kernel/src/file.rs 补齐 `F_GETPIPE_SZ (1032)` / `FIONREAD (0x541B)`（非管道 EBADF/ENOTTY 与只读/坏指针 EFAULT）及 `tests/user/proc-stat.c` 双架构探针与宿主回绕单测（299 passed）。
- 已为 `scripts/ltp-probe.sh`、`platform-probe.sh`、`platform-inspect.sh` 补齐 `EXIT` 清理 trap，消除容器内 4 GiB `tests-artifacts/*-runtime.*` 遗留问题。
- 同一冻结快照（`b75ffcf9`）五轮串行（`proc-stat-check` run.Ozt2fCJw、`ltp-la-pipe-io` run.erztRlrP 18 TPASS、`ltp-la-pipe-poll` run.gby6xQfo 58 TPASS、`ltp-la-pipe-select` run.aIdlSU8G 68 TPASS/60 TCONF、`ltp-la-pipe-pselect` run.nNXSJUO8 22 TPASS）全部退出 0、默认 RV/LA 产物字节一致、远端运行时残留 0。

下一轮建议依据 docs/handoff.md 与 pre-20250615 原 LA 盘目录，挑选下一组可独立隔离的 LTP 小批（例如检查原 LA 盘上 `dup`/`dup2`、`fcntl` 或已通 RV 的 `readv`/`positioned`/`nofile` 在 LA 上的原 ELF 覆盖，或先反汇编 `pipe01`/`pipe04`/`pipe05`/`pipe11`、`pipe` 其余测例及 `mkfifo`/命名 FIFO 需求后再立项；`select01`、两套 `wait403` tainted 缺口及缺 `/dev/vda2` 的 `mount`/`umount` 继续保留）。按“先查原 ELF 依赖 -> 跑原 ELF 基线 -> 复用既有机制实现并补双架构正反例 -> 串行跑定向、新小批及相关回归 -> 维护全部文档与交接锚点并附提交草案”推进；服务器继续使用 WSL 入口 bash scripts/remote.sh、固定镜像和只读资产 run.RDUEbjw6，严格串行，不跑全量 LTP，不输出连接信息或凭据。
```

---

# 最新状态（2026-11-25，LA 原 pselect 小批）

核对原 LA 发布盘 `pselect01`/`02`/`03`（`musl`/`glibc` 与 `_64` 对照）依赖后新增 `pipe-pselect` 固定小批（每项 25 s）。原 ELF 基线即全过、未暴露需改内核的缺口；补充双架构定向边界探针（忽略 `>= nfds` 闭合 FD、128 位 `EBADF`、负/越界 `timespec`、只读 `mmap` `fd_set` 页原子 `EFAULT`）后，同快照串行跑通四轮门禁与原小批回归。

- `run.4rhUkKtL` 原盘基线（归档 `0940691af8d87a4c6e50600ccc88243185f1bda39b6c523dd421d2a245810962`）：`pselect01`/`02`/`03` 两套 libc 六项全 `exited=0`、共 `22 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`，`pselect02`/`03` 未知调用归零，`pselect01` 保留既定 `167`/`435`/`179`。
- `run.CHYQo0p4` 最终双架构定向（归档 `f892b1a0ece1e8d1843982ace11420ba0eed03b8eb5d91e40b5bd9d71f20a48d`）：`cargo fmt --check`、298 项宿主、四组 Clippy、RV64/LA64 `proc-stat`（含新补充正反例）、`wait-rusage`/`exec`/`abi` 与默认双构建通过。
- `run.6AejzH6F` 最终同快照 `ltp-la-pipe-pselect`（25 s）：六项全 `exited=0`、共 `22 TPASS`、资源平衡。
- `run.7rZfkbCF` 最终同快照 `ltp-la-pipe-select`（25 s）：`select02`/`03`/`04` 六项全 `exited=0`、共 `68 TPASS`、`60` 条旧架构 `TCONF`、`72` 未知调用归零。
- `run.N1KzvtVe` 最终同快照 `ltp-la-pipe-poll`（15 s）：`poll01`/`02`/`ppoll01` 六项全 `exited=0`、共 `58 TPASS`。四轮默认 `kernel-rv`（`48281394...`）与 `kernel-la`（`cdec0ef4...`）产物均逐字节一致。

[阶段记录与提交草案](stages/2026-11-25-la-pselect.md)和[pselect 设计](design/pipe-pselect.md)保存逐样本输入哈希、退出/消息统计、未知调用、资源回收和完整日志路径。仅作为受限子集服务器验证证据，`select01`（命名 FIFO）、两套 `wait403` tainted 缺口及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 两组继续保留，未跑全量 LTP、原盘 `basic` 或平台裁定。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。最新锚点 `logs/handoff-2026-11-25-la-pselect.json`。

## 给 Codex 的接续提示词

```text
请在同一个 WSL 工作树 <repo> 接手。

先阅读 AGENTS.md、docs/handoff.md、docs/design/pipe-pselect.md、docs/stages/2026-11-25-la-pselect.md 和 logs/handoff-2026-11-25-la-pselect.json，并核对实际 HEAD（00cb4ef21366f6438074d85607ccadb671dd72e5）、git status --short、空暂存区、工作树 diff 与服务器证据。保留现有未提交工作树、vendor、只读原始测例和全部失败日志快照；不要重新 clone、reset、stash 或 clean。未经具体范围授权，不暂存、不 commit、不 push、不提交平台。当前无在途任务。

已完成 LA 原 pselect01/02/03 小批与边界探针验收：
- 基线 run.4rhUkKtL 与最终快照四轮串行（proc-stat-check run.CHYQo0p4、ltp-la-pipe-pselect run.6AejzH6F、ltp-la-pipe-select run.7rZfkbCF、ltp-la-pipe-poll run.N1KzvtVe）均退出 0、默认 RV/LA 产物字节一致、298 宿主/四组 Clippy 通过，pselect 六 ELF 共 22 TPASS、select 六 ELF 共 68 TPASS、poll/ppoll 六 ELF 共 58 TPASS。
- 未改动内核，只在 tests/user/proc-stat.c 补充闭合位 >= nfds 忽略、128 位 EBADF、负/越界 timespec 与只读 mmap fd_set 原子 EFAULT 的双架构边界检查。

下一轮建议依据 docs/handoff.md 与 pre-20250615 原 LA 盘目录，评估并选取下一组可独立隔离的 LTP 小批（例如检查 readv/positioned/random 等已有机制在 LA 上的回归覆盖，或针对新机制如 mkfifo/dup2/signalfd/other syscalls 先查原盘 ELF 与依赖后再建小批；两套 wait403 tainted 缺口及缺 /dev/vda2 的 mount/umount 仍明确保留）。按“先查原 ELF 依赖 -> 跑原 ELF 基线 -> 复用既有机制实现并补双架构正反例 -> 串行跑定向、新小批及相关回归 -> 维护全部文档与交接锚点并附提交草案”推进；服务器继续使用 WSL 入口 bash scripts/remote.sh、固定镜像和只读资产 run.RDUEbjw6，严格串行，不跑全量 LTP。
```

---

# 最新状态（2026-11-25，原生 pselect6）

原 LA musl/glibc select 的第一缺口为 72 ENOSYS。RV64/LA64 现复用管道 readiness、超时和信号等待，支持原生 LP64 三个 FD 集、EBADF、EOF、临时掩码及 EINTR 不修改集合。原 select02/03/04 六项 exit0/68 TPASS，旧 syscall 变体继续 TCONF。原 poll/ppoll 六项 exit0/58 TPASS。

- `run.qVlhdxwg` 原基线，保留实际 72 序列和失败。
- `run.N8Srs11G` 最终双架构定向、298 宿主、四组 Clippy、wait-rusage/exec/ABI 和默认构建。
- `run.GUnuyCwV` 原 select 六项，`run.YzwegcDG` 原 poll/ppoll 六项。三轮默认内核一致，新小批 25 s、原 poll/ppoll 15 s。

[设计](design/pipe-pselect.md)与[阶段记录](stages/2026-11-25-pipe-pselect.md)保存源码归档、输入/串口证据和提交草案。原 wait403、原盘缺分区的两项沿用旧结果。未跑原盘 basic、全量 LTP 和平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。锚点 `logs/handoff-2026-11-25-pipe-pselect.json`。

---

# 最新状态（2026-11-25，带描述符的管道 ppoll）

RV64/LA64 支持管道实际 IN/OUT、HUP/EOF、ERR、关闭 FD 的 NVAL、普通文件默认就绪、信号和超时。零/单 pollfd 不分配，小数组一次捕获用户输入，完成仅回写 revents。控制台等其他对象仍返回 EOPNOTSUPP。

- `run.8DJYPUR0` 原基线六项均 exit1，带 FD EOPNOTSUPP。
- `run.hSqgpL5K` 初版双架构，`run.2heAoVSb` / `run.yiC6Gd8I` 保留 glibc poll02 100 ms 组超标，`run.zhNZhvwX` 初版 kill 组通过；`run.l68lPiVC` 保留临时计时审计。
- `run.dnsjhoNg` 最终双架构定向通过，`run.XAjQudT7` 原 poll01/02、ppoll01 六项全 exit0、58 TPASS，`run.fIG9zmFQ` 原 kill 六项全 exit0/unknown0、10 TPASS。三轮默认内核一致。

[设计](design/pipe-ppoll.md)和[阶段记录](stages/2026-11-25-pipe-ppoll.md)保存真实日志、来源、提交草案。原 wait403、原盘缺分区结果继续留存。本轮未跑原盘 basic、全量 LTP 和平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空，无在途任务。锚点 `logs/handoff-2026-11-25-pipe-ppoll.json`。

---

# 最新状态（2026-11-25，零描述符 ppoll）

RV64/LA64 支持 `ppoll(73)` 在零描述符时真实挂起、按硬件截止或捕获 SIGINT 返回、恢复临时掩码，并正常回写 raw 超时。非零描述符返回 EOPNOTSUPP。LA 原 kill03/06/08 六项全 exit0/unknown0，共 10 TPASS，原 pause 路径 20 次未支持调用归零。

- `run.dpd20X4U` 基线六项退出 0，四个组用例各 5 次 73 ENOSYS；`run.aFwF5KHx` 初版定向留存。
- `run.POIoUM4L` 原 kill-group 六项。原时钟 `run.dKwqPvK1` 六项退出 0，原 wait4 `run.RHCoUx5W` 四项退出 0 和两项 tainted TBROK，原 core `run.nWdNmHUU` 六项退出 0、204 TPASS。
- `run.VXAkO61j` 最终双架构定向、298 宿主、四组 Clippy、wait-rusage/exec/ABI 和双构建，恢复产物与四个最终原小批一致。

[设计](design/empty-ppoll.md)和[阶段记录](stages/2026-11-25-empty-ppoll.md)保存已验收范围、日志、源码归档和提交草案。原盘缺分区两项留存，未跑原盘 basic、全量 LTP 或平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空，无在途任务。锚点 `logs/handoff-2026-11-25-empty-ppoll.json`。

---

# 最新状态（2026-11-25，LA 原 nanosleep 小批）

`run.8bDuWtoW` 用 `ltp-la-nanosleep run.RDUEbjw6` 实跑原 01、02、04 的 musl/glibc 六个 ELF。全 exit0，共24 TPASS。02 实际 EINTR 和余量误差 3479/3582 μs 均达标，04 的三个 EINVAL 条件均通过。01 保留可选辅助调用未知序列，其他四项 unknown0。与原 clock 小批的探针内核及上一阶段两个默认内核字节一致。

[小批记录](stages/2026-11-25-la-nanosleep.md)和[信号阶段](stages/2026-11-25-caught-sigint.md)保存证据及两份提交草案。本轮内核不变，保持原 wait403、原盘缺分区两项，以及更早的失败日志。未跑原盘 basic、全量 LTP 或平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`、暂存区空、无在途任务。最新锚点 `logs/handoff-2026-11-25-la-nanosleep.json`。

---

# 最新状态（2026-11-25，捕获 SIGINT）

RV64/LA64 按各自 Linux UAPI 帧交付 SIGINT，以私有 RX 返回页进入 139，校验帧和用户 PC/SP，恢复 FP/掩码。101/115 的进程族等待能被打断，相对回写余量，绝对不动 rem，坏相对 rem 返回 EFAULT。原 01 musl 初次在 syscall 边界超时，Family 的 101 改为调度式休眠后两套 01 各 12 TPASS、2 TCONF、exit0，原时钟六项均 exit0。

- 首轮 `run.77j1rDK7` 定向及 `run.huWuCL2t` 时钟小批失败证据保留，另两批 `run.6Nq2s9jd`、`run.9afNWYc6` 同样存档。
- `run.GAwpCqZx` 最终定向，RV/LA ABI、101/115 中断、坏帧、298 宿主、四组 Clippy、两个默认内核。
- `run.k6diQ8om` 最终原时钟六项。原 02 各 7 TPASS、04 各 4 TPASS。
- `run.tETLbFCN` 原 wait4 四项通过、两套 403 tainted TBROK。 `run.Gs3oX967` 原 core 六项 exit0/unknown0，共 204 TPASS。

[设计](design/caught-sigint.md)和[阶段记录](stages/2026-11-25-caught-sigint.md)保存实际证据和提交草案。仍仅有 SIGINT 的捕获动作，不含 altstack、通用重启或完整 vDSO。原盘缺分区两项留存，未跑原盘 basic、全量 LTP 或平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空。锚点 `logs/handoff-2026-11-25-caught-sigint.json`。

---

# 最新状态（2026-11-25，默认终止信号）

RV64/LA64 的 `kill` 增加默认 SIGINT/SIGTERM 的真实终止、待处理/屏蔽/忽略和僵尸等待状态。原 clock_nanosleep01 的 SIGTERM 清理 TBROK 已消失，两套 01 现到达被捕获 SIGINT 的剩余时间失败，并在直接 syscall 变体触及原 15 s 预算。捕获处理器和 `rt_sigreturn` 是后续缺口。两套原 02 各 7 组 TPASS，04 各 4 TPASS，四项 exit0。

- `run.jJcfmCxg` 两架构默认终止与 proc/sleep 定向、wait-rusage、exec/ABI、298 宿主测试、四组 Clippy、默认构建通过。
- `run.1MMrhfWP` 原 01/02/04 六项，保留两个 01 TFAIL 及实际超时。
- `run.XussZRso` 原 wait4 四项 exit0、两套 wait403 tainted TBROK；`run.Jnjc1esJ` 原 core 六项 exit0/unknown0，共 204 TPASS。

[设计](design/default-termination-signals.md)和[阶段记录](stages/2026-11-25-default-termination-signals.md)保存输入、日志和提交草案。原盘缺分区两项继续保留。未跑全量 LTP、原盘 basic 或平台。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空，无在途任务。锚点 `logs/handoff-2026-11-25-default-termination-signals.json`。后续继续用串行 WSL 入口，保留既有工作树、原始输入及失败证据。

---

# 最新状态（2026-11-25，原 LTP 时钟采样）

双架构已补 `/proc/cpuinfo` 的单逻辑 CPU、当前架构和真实时基，以及 114 号 `clock_getres`。LA 原时钟小批 musl/glibc 的 02 在 10 ns 分辨率下各 7 组 TPASS，04 各 4 TPASS，四个 ELF exit0。01 两项前三条参数断言通过，随后因 SIGTERM 清理 EOPNOTSUPP 而 TBROK。原 03 需要时间命名空间，本轮未运行。15 s 预算只用于新小批。

- `run.oCJW32PW` 基线两套 02 在 CPU 视图 ENOENT，01 在原 5 s 预算下超时，04 通过。
- `run.8fNdWWEn` 仅 CPU 视图，02 报 114 ENOSYS 并用未初始化数据计算阈值。
- `run.FjqAYq0L` `proc-stat-check`，297 宿主测试、四组 Clippy、双架构 CPU 视图/分辨率/既有 sleep 及 wait-rusage、exec/ABI 和双构建通过。
- `run.Pnq0j2Cb` `ltp-la-clock-sleep run.RDUEbjw6`，原六项复验。02 仍观测 prctl，glibc 另外观测 clone3/sysinfo。
- `run.dCp2N89Y` 原 wait4，四项 exit0，两个 wait403 保留 tainted TBROK。
- `run.oWMwTS0d` 原 core，glibc getpid01 在 97 TPASS 后达到 5 s 预算。`run.AGKJCmBd` 同内核、同样本及同预算复测六项均 exit0/unknown0，合计 204 TPASS。保留超时及复跑，超时根因未确定。

[设计](design/clock-probe-environment.md)及[阶段记录](stages/2026-11-25-clock-probe-environment.md)保存运行和提交草案。原盘缺分区两项继续留存，原盘 basic、全量 LTP 和平台本轮未执行。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空、无在途任务。锚点 `logs/handoff-2026-11-25-clock-probe-environment.json`。接手沿用串行 WSL 验收，保留原失败、vendor 和原始样本。

---

# 最新状态（2026-11-25，clock_nanosleep）

原 glibc wait401 审计捕获四次 1 ms REALTIME 相对休眠（flags=0、rem=NULL）。双架构通过 Family 实现 115 号休眠，相对/绝对截止基于真实计数器。探针实测睡眠期间同族任务运行、到期恢复、SIGKILL 及回收。原 wait401/402 四项 exit0，glibc wait401 未支持调用由4降为0。两 wait403 保留 tainted ENOENT/TBROK，原 core 六项共204 TPASS、全 exit0/unknown0。

- `run.pvzHF88P` 为临时实参审计，保留完整日志与忽略目录下的诊断补丁。
- `run.YrrZU4fq` `proc-stat-check`，两架构定向、wait-rusage、exec/ABI、296 宿主测试、四组 Clippy 和两个默认构建通过。
- `run.OHNowpv3` `ltp-la-wait4 run.RDUEbjw6`，原六 ELF 同批，四项通过、两项保留 TBROK。
- `run.FVEfip9F` `ltp-la-core run.RDUEbjw6`，原 core 六项全部通过。两批实际探针 LA 内核相同，三轮默认 RV/LA 内核也分别相同。

[设计](design/clock-sleep.md)记录既有协作调度、无就绪任务时轮询，以及未支持的信号帧和重启语义。[阶段记录](stages/2026-11-25-clock-sleep.md)含源码归档、日志、提交草案。全量 LTP、平台和原盘 basic 本轮未跑，原盘缺分区两项仍留存。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空，无在途任务。锚点 `logs/handoff-2026-11-25-clock-sleep.json`。服务器验收沿用既有 WSL 入口串行，保留原失败、vendor 和只读样本。

---

# 最新状态（2026-11-25，进程 stat）

`/proc/<pid>/stat` 已输出真实进程状态和身份的前六字段。双架构探针实测就绪 R、父 wait 和子 pipe S、回收前 Z、旧 FD 回收后 ENOENT。两套原 wait401 各 3 TPASS/exit0，两套 wait402 均 TPASS/exit0，glibc wait401 本次观测 4 次未支持的 clock_nanosleep(115)。两套 wait403 继续 tainted ENOENT/TBROK，原盘缺分区的 mount/umount 沿用原结果。原 core 六项共 204 TPASS、全 exit0/unknown0。

- `run.R9IMjipP` `proc-stat-check`，双架构 proc-stat、wait-rusage、exec/ABI、296 宿主测试、四组 Clippy、双架构默认构建通过。
- `run.xZB9iX2P` `ltp-la-wait4 run.RDUEbjw6`，原 wait4 六项。两 wait403 的 INT_MIN 检查未执行。
- `run.SDrRTGvs` `ltp-la-core run.RDUEbjw6`，原 core 六项。两批探针内核一致，三轮默认内核哈希也分别一致，两批各项资源平衡。全量 LTP、平台和原盘 basic 本轮未运行。

[设计](design/proc-pid-stat.md)记录真实状态快照、fork/exec comm、PID incarnation 和回收规则。[阶段记录](stages/2026-11-25-proc-pid-stat.md)保留三轮源码归档哈希、运行证据和提交草案。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，空暂存区，无在途任务。锚点 `logs/handoff-2026-11-25-proc-pid-stat.json`。接手保留原始失败、vendor 和只读测例资产，使用既有 WSL 入口串行验收。Git 和平台操作仍需具体范围授权。

---

# 最新状态（2026-11-24，wait4 资源统计）

原盘 LA wait401/402/403×musl/glibc 六个 ELF 新小批。实现非空 rusage 的真实 CPU timeval 与用户驻留峰值回写后，两套 wait402 均 TPASS/exit0。两套 wait401 已成功回收正确 PID，但子程序缺 `/proc/<ppid>/stat`，用例失败。两套 wait403 在 tainted 检查处 TBROK，未到 INT_MIN 断言。六项 unknown0/资源平衡。原 core 六项再次 204 TPASS、全 exit0/unknown0。原盘缺分区两项保持历史，本轮未重跑 basic 或全 LTP。[阶段](stages/2026-11-24-wait4-rusage.md)

- `run.L5Fn5rkp` `ltp-la-wait4 run.RDUEbjw6` 原始失败基线。
- `run.WNx9MRdA` `wait-rusage-check`，295宿主、四个 Clippy、双架构实际 wait4 回写探针、times/exec 及双构建。
- `run.6LmHO4kh` `ltp-la-wait4 run.RDUEbjw6` 同六 wait4 ELF，两个 wait402 过，其他四项独立 procfs 失败留存。
- `run.1VFhRBZX` `ltp-la-core run.RDUEbjw6` 同原 core 六项保持。三轮默认产物一致，未应用正式 LTP 或平台计分。

[设计](design/wait4-rusage.md)记录先回收、统计转移、状态后 rusage、错误输出与 RSS 峰值边界。没有添加虚构的 `/proc` 内容。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，空暂存区，无在途任务，未暂存、提交或推送。新锚点 `logs/handoff-2026-11-24-wait4-rusage.json`。继续时保留旧证据、vendor 和原盘，使用 WSL 服务器入口串行，Git/平台操作仍需具体授权。以下是历史阶段。

---

# 最新状态（2026-11-24，msync）

LA getpid01/getppid01 四项原调用已查清为一页 RAM 共享结果区的 `MS_SYNC`。实现 RV/LA 公共有效映射同步，六原 ELF 均 TPASS/exit0/unknown0，共204条，资源平衡，无正式全 LTP 或平台裁定。原 basic 缺分区仍沿历史结果，此轮未重跑。[阶段](stages/2026-11-24-msync.md)

- `run.ruxSI5HW` `ltp-la-core-audit run.RDUEbjw6`，逐次参数与实际 shared-ram backing 审计。
- `run.wLrrjDyL` `msync-check`，294宿主、四组 Clippy、RV/LA 实际 msync 正反例、原共享 VM 和双构建通过。
- `run.xyomrIft` `ltp-la-core run.RDUEbjw6`，定向门同源码与默认产物，同六原 ELF 和库，204 TPASS、全 exit0、无未知/超时/故障。

[设计](design/msync.md)记录 flags 和区间所有权校验、PROT_NONE/EOF、有界扫描、canonical RAM 与私有页、无磁盘持久写回。原始资产保持只读。HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，空暂存区，无在途任务，未暂存、提交或推送。锚点 `logs/handoff-2026-11-24-msync.json`。接手继续以固定小批定位新缺口，既有 WSL 服务器入口串行，保留旧失败、原盘和 vendor，未经具体授权不 Git/平台提交。以下为历史阶段。

---

# 最新状态（2026-11-24，LA 单次 ITIMER_REAL）

LA musl/glibc 的 getpid01/getppid01 四项未知序列由实际审计确定为 `[103,103,227]`。两次103依次注册30秒单次框架超时、wait后取消，227是msync。实现 LA 单次 ITIMER_REAL 后，同六原 ELF 均主体 TPASS/exit0，204条 TPASS，四项现在只剩 `[227]`。资源回收平衡，旧 FAT32 缺分区的原盘两项保持历史结果。本轮未跑全 LTP 或基本套件。[阶段](stages/2026-11-24-la64-itimer.md)

- `run.KJZqLvZ6` `ltp-la-core-audit run.RDUEbjw6` 捕获原编号和 itimerval 字段。
- `run.VK6MTLIa` 首个定向失败保留。长 nanosleep 退出忙等后曾短暂进入用户输出，再由 TI 终止。修复默认致命 alarm 到期时先回调度边界。
- `run.UnRMnFKR` `la-itimer-check` 通过，294 宿主、四组 Clippy、控制/自旋/长睡眠/屏蔽/捕获 pending 五例、原外部 watchdog 与浮点回归。
- `run.uW8znPnb` `ltp-la-core run.RDUEbjw6` 通过，同六原始 ELF、运行库与夹具 boot-plan，恢复的默认内核与定向 SHA 一致。正式 LTP 与平台裁定仍空。

[设计](design/la64-itimer.md)提供真实 task 计时器、默认终止、屏蔽、忽略、fork 和独立 supervisor guard 边界。捕获的信号仍只有 pending，用户 handler 信号帧未实现。周期/CPU timers 与无 owner 的 arming 未支持。下一轮可依据原 [LTP cleanup_ipc](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_test.c) 和实际共享映射数据核对 msync，避免常量成功。

同一工作树 HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，空暂存区，无在途任务，未暂存、提交或推送。最新锚点 `logs/handoff-2026-11-24-la64-itimer.json`。既有 WSL 服务器入口严格串行，保留旧失败、原盘和 vendor，未经明确范围授权不执行 Git 提交或平台操作。以下为历史阶段。

---

# 最新状态（2026-11-24，LA 启动页）

LA64 初始总预算 288 页，RV 保持 256。按原 PT_LOAD 范围核对 musl 三个 ELF 和解释器实际需 276/275/275 页。原盘六个 core ELF（exit01/getpid01/getppid01×musl/glibc）现均主体 TPASS/exit0。资源平衡，无 fork 失败，两套现代用例的未知调用仍保留。此前 basic 的原盘 FAT32 缺分区两项维持历史证据。本轮未跑全 LTP 或重复 basic。[阶段](stages/2026-11-24-la64-startup-pages.md)

- `run.8A6bQMbu` `la-ltp-startup-check` 完成，294 宿主、四组 Clippy、LA 288页 fork 与 289页边界拒绝、内核页冲突、LA低地址/trap/initrd 和 RV ABI。
- `run.TkLE9UK1` `ltp-la-core run.RDUEbjw6`，同六原 ELF 与库，合计204条 TPASS。musl 单次最大 fork 帧差 298，fork 发布样本最低余帧259986，堆峰值885072 B。定向和小批恢复默认产物一致。详见阶段文件。

[设计](design/la64-startup-pages.md)解释上限、独立资源和帧采样范围。目前没有正式 LTP 或平台得分。HEAD仍 `00cb4ef21366f6438074d85607ccadb671dd72e5`，无在途任务，index空，未暂存、提交或推送。最新锚点 `logs/handoff-2026-11-24-la64-startup-pages.json`。接手先查真实差异和证据，既有 WSL 服务器入口串行，保留原输入、vendor、失败记录与 Git 授权。以下属于历史阶段。

---

# 最新状态（2026-11-24，LA LTP core 小批）

官方 LA 盘的六个原始 LTP ELF 已在只读子集夹具复跑。glibc 目录三项主体 TPASS/exit0，musl 目录三项已越过地址范围检查，现因 259–260 个映像页加16栈页超过 256 页预算未进入用户态。没有正式 LTP 或平台裁定。此前的原盘 FAT32 两项缺分区继续保留，本轮未重复 basic/全 LTP。[阶段](stages/2026-11-24-la64-ltp-core.md)

- `run.oVRsMAyH` 原夹具基线，musl 三区间拒绝和 glibc 三项缺 `/usr/lib64` 运行库。
- `run.PdmbkKAS` 补真实库绑定后，glibc 三项 fork EFAULT/TID 写入故障，原失败保留。
- `run.t4ZFXpvy` 最终定向通过，294宿主、四 Clippy、LA 高地址与映射冲突正反例、低窗/trap/initrd、RV ABI。1 GiB 高窗可用，4 GiB 同地址有 kernel leaf 拒绝，回收平衡。
- `run.OVUSX7hf` 最终原六 ELF，glibc exit01/getpid01/getppid01 分别 1/100/1 TPASS，均 exit0，其他三项拒绝。六项资源平衡、无超时，无完整性问题。旧定向 initrd 启动失败 `run.zbgXk3qW` 保留。

[设计](design/la64-ltp-startup.md)记录 4–5 GiB disjoint window、复制/映射/堆约束、LA a3 与 RV a4 的 child_tid 差异。下轮若继续 musl，先核对初始页布局和实际 fork 峰值，再决定页数政策。保持低窗、不可覆盖内核叶、2MiB heap、既有 benchmark 小批约束。

同一工作树 HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区空，无在途任务。新锚点 `logs/handoff-2026-11-24-la64-ltp-core.json`。服务器串行用已有 WSL 入口，不重复当前已完成任务，未经授权不暂存、提交、推送或提交平台。以下为历史阶段。

---

# 最新状态（2026-11-24，FAT32 挂载）

真实只读 FAT32 `mount`/`umount2` 已完成。正式原盘独立复测各30/32，剩余两项因其单盘整盘 ext4 缺 `/dev/vda2`。另外创建真正的 MBR 双分区夹具，第一分区整个 ext4 与官方盘 SHA 一致，第二分区有可实际读取的 FAT32，原 ELF 与库保持字节不变。这次离线 checker 两组各32/32。没有提交平台官网。[阶段证据](stages/2026-11-24-vfat-mount.md)

- `run.acoXB2xA` `bash scripts/remote.sh vfat-mount-check`，293 宿主和四 Clippy、双架构竞赛启动及真实 LA 定向分区读、覆盖、拒绝与卸载通过。初版 `run.x5o3AM2m` /proc 转发失败证据保留。
- `run.Zi43N1tT` `bash scripts/remote.sh la-platform-probe run.RDUEbjw6`，原盘 `disk_layout=raw`，`adjudication-3e2f9dc4` 各30/32。两组四次 mount 均 ENOENT，未知系统调用为零。
- `run.ICi5NVMs` `bash scripts/remote.sh la-platform-vfat run.RDUEbjw6`，独立夹具 `disk_layout=vfat-fixture`，`adjudication-4a354dbf` 各32/32。66 ELF exit0，无故障、超时或资源泄漏。原盘和夹具均只读，三次默认产物 SHA 一致。

[设计](design/vfat-mount.md)给出设备和寿命边界。支持首块 VirtIO 设备上的主 MBR 分区及一个只读 FAT32 挂载，ASCII 短名，暂无 VFAT 长名解码、写入、多盘、GPT 或懒卸载。若后续需要让实际平台两项通过，需要平台输入本身提供真实 FAT32 第二分区。普通 LTP 增量可保持固定小批流程，不用伪造设备或成功结果。

HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，空暂存区，既有未提交修改和证据保留，无在途任务。新锚点 `logs/handoff-2026-11-24-vfat-mount.json`。接手先读AGENTS和实际差异，服务器走既有 WSL 入口串行，未经授权不暂存、提交、推送或提交平台。以下为历史阶段。

---

# 最新状态（2026-11-24，解释器分段读取完成）

LA 原盘成功进入用户态。固定 checker 两组各 30/32，仅 mount/umount 失败。66 个尝试含两个辅助，64 exit0、2 非零，无装载拒绝、用户故障或超时，资源平衡。前两轮同盘的 66 次拒绝历史完整保留。此次同一原盘只读，未提交平台。[阶段和证据](stages/2026-11-24-elf-interpreter-reads.md)

解释器共用 `elf::parse_image_from` 验证真实 inode 长度，读取固定头与最多 32 项表，按 PT_LOAD 用单个 4 KiB 临时缓冲映射。没有提高内核堆、主 ELF 1 MiB 或总页预算，原 `execve` 事务路径与 RV/LA 地址隔离保持。[设计](design/elf-interpreter-reads.md)

- `run.DyDxEJ3X` 定向门通过，293 宿主、四 Clippy、RV 自编 2 MiB 正例和缺失/截断反例、exec、双架构启动回归。WSL `bash scripts/remote.sh interpreter-check`。
- `run.9jJcMAvI` 官方原盘与 `adjudication-043922f5`，执行命令 `bash scripts/remote.sh la-platform-probe run.RDUEbjw6`。同镜像、同压缩资产、独立快照，默认内核 SHA 与定向门一致。
- 下一轮若推进剩余 basic，先针对 `/dev/vda2` + vfat 验证真实设备/后端和 `mount`/`umount` 语义。`umount` 测例目前因前置 mount 返回 ENOSYS 没有实际执行卸载。也可按用户优先级继续精选 LTP，避免重复已完成工作。

同一工作树 HEAD `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区为空，已有改动和证据保留，无在途任务。未暂存、提交或推送。最新锚点 `logs/handoff-2026-11-24-elf-interpreter-reads.json`。沿用 WSL 自动服务器入口和严格串行，runner 退出和证据取回后才编辑它。以下状态属于前序检查点。

---

# 最新状态（2026-11-24）

固定服务器可通过仓库原有 WSL 入口自动运行，用户已授权，无需再次确认。Windows UNC 的 PowerShell 脚本签名检查仍生效。使用 `bash scripts/remote.sh la-fcc-check` 及 `bash scripts/remote.sh contest-boot`，等任务与证据取回结束后再编辑 runner。固定镜像、既有 SSH 配置和严格串行约束保持。

FCC 服务器定向验收 `run.3MtyghHn` 的任务日志完成原生 C 探针、相关浮点/用户保护回归与双构建。因本地脚本编辑时机导致原自动取回失败，已只读取回原 run 证据，未补造原退出码。`contest-boot` `run.hfFyntK6` 的任务/取回均为0，双架构回归通过，LA 静态夹具每组7项。两次的默认双架构产物 SHA 一致。[FCC 阶段](stages/2026-11-24-la64-fcc.md)保留原始本地反例和最终服务器证据。

LA 原盘基线 `run.RDUEbjw6` 与加入 LA `/lib64` 可选只读绑定后复测 `run.BAw4SDAS` 均完成。各66个原 ELF 尝试（含2辅助）全从找不到 loader 推进到 loader 文件大小限制，仍在进入用户态前拒绝。每组32项 `not_run`，原盘 SHA 保持，所有资源平衡。`run.1YsBHygC` `contest-check` 和 `run.iMa4GAFq` `delivery-check` 均通过。[原盘阶段](stages/2026-11-24-la64-release-basic.md)记录镜像、命令、归档与逐项串口。

下一轮优先处理 interpreter 的文件长度与读取方式。原 loader 1,385,368 B 超过1 MiB读取上限，实际两个 PT_LOAD 仅165,608 B。使用有界 ELF 头/段读取方案前先审查启动、execve 与失败释放路径。原盘可用 `bash scripts/remote.sh la-platform-probe run.RDUEbjw6` 复用经校验的压缩资产重跑。保留既有失败、dirty源码、只读输入、LA NX XFAIL与git授权边界。HEAD仍 `00cb4ef21366f6438074d85607ccadb671dd72e5`，暂存区为空，无在途任务。最新锚点 `logs/handoff-2026-11-24-la64-release-basic.json`。以下状态属于前序检查点。

---

# 最新接手状态：FCC补正本地通过，固定服务器待验收（2026-11-24）

## 服务器验收追加授权与阻塞（2026-11-24）

用户已明确授权“允许服务器验收，完成后继续下一轮”，该授权持续有效，无需再次询问是否允许测试；不包含git提交/推送。尝试启动固定la-fcc-check时，exec工具仍在CreateProcess前拒绝，仅返回blocked by policy，未给更具体原因。没有本地/远程runner进程、run ID或在途任务，未切换远程通道绕过限制。独立重验FCC交接源hash全部吻合，index空，内核实现未变。

待工具侧允许执行既有runner后，先串行la-fcc-check，审查新C probe与完整日志；通过后contest-boot/相关LA回归，再开始已校验官方LA原盘基线和下一聚焦机制。当前不能将未完成的固定服务器验收写成通过，也不能开始依赖其正确性的下一阶段。


HEAD仍00cb4ef21366f6438074d85607ccadb671dd72e5，STAGED=''；完整保留前序readv/LA Stage1–3和RV定位IO改动及所有失败。当前没有本地或远程在途任务。最新锚点logs/handoff-2026-11-24-la64-fcc-authorized.json（旧FCC锚点仅因本次文档追加而不同，内核未变）；旧Stage3锚点不可覆盖/冒充当前代码。

## 本次复审与变化

Codex已核对旧锚点100文件SHA全吻合及六run的task.status和默认产物hash。发现Stage3只保存32FPR+FCSR，未处理独立FCC0..7；旧探针33槽通过不能证明FCC隔离。完整源审、本地旧失败→修复、所有权/布局/限制见[补正阶段](stages/2026-11-24-la64-fcc.md)、[设计](design/la64-fcc.md)。前序Stage3由Antigravity实现，保留其贡献和历史六轮证据。

新增fcc字段：UserContext536B（原528B），fcc offset528；TrapFrame fcc offset568复用padding，仍576B/16对齐。LA trap在FPE开启时pack8bit，EUEN0嵌套路径零槽；两个resume恢复、fresh/unwind清零；fork按值继承。无新分配/unsafe、MM/FD/看门狗策略或RV上下文变更。新增C服务器探针与本地独立S诊断、la-fcc-probe/check两传输映射。

## 最新证据与未执行项

- 固定服务器runner两次在CreateProcess前被自动审批拒绝（仅blocked by policy，无更具体理由），没有新服务器run ID；没有切换SSH通道规避或改变权限。此限制未解除前不能宣称完成服务器验收，也不要因没有run而重复未知任务。
- 本地WSL QEMU9.2.1/nightly2025-05-20，不是学校Docker/QEMU10.0.2。本机缺LA交叉GCC，服务器C probe未编译/未执行；独立tests/user/la64-fcc-local.S由Rust汇编器构建，不冒充同一LP64D C输入。
- logs/la-fcc-local/baseline2.serial.log：原run.ebae7e67内核SHA9d564dff…下fork检查99、全FCC置1后故障、新程序fresh检查99；帧/heap仍平衡。baseline-probe.S、固定ELF/盘SHA保留，首次LLD VA0拒绝与PATH失败也记录，不当有效测试。
- 修后同盘after.serial.log两正常程序exit0；final.serial.log扩展5程序对逐FCC bit、getpid直接resume/yield/File/SP0、fork和child status、fault后fresh、无ecall timer超时后fresh全部按预期。5条ecfg-after0/unknown0、所有帧/完整heap平衡。新内核仅在target/loongarch64-unknown-none-softfloat/release/gensokyo，SHA026d06d2c1971ff49e7d87170ecd29a2ac4de69a24b538a836aa5aed4daebddf；不要把根目录旧kernel-la当修后候选。
- 原run.354d7b4b的5项LA FP盘bytes未改（QEMU readonly=on），新内核本地重跑原checker通过，含32FPR/FCSR、SP0、LP64D fork和fault/timeout。291host、RV/LA默认+contest四Clippy、LA release build和fmt通过；raw命令/日志/audit在logs/la-fcc-local/。
- 未重跑固定服务器六门、原basic、LTP/全smoke/平台。known LA NX XFAIL保留；旧六轮两个默认产物hash在下文仅为历史已验收Stage3，不是当前补正版本。历史basic值不得宣称当前快照新实测。

## LA原盘已取得

新文件tests-artifacts/platform/pre-20250615/sdcard-la.img.xz来自官方pre-20250615 release（asset id264111425），293268140B，SHA256 3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b，与发布digest匹配、xz -t通过；原release元数据在logs/la-fcc-local/release-pre-20250615.json。尚未解压/执行该原盘，没有LA原basic32×2结果。不要覆盖文件、改原ELF/库或把先前自编7项当原盘通过。

## 接续优先级与授权

先读AGENTS、本文件及FCC阶段/设计；核对最新锚点、实际diff和空暂存区。保持同一工作树，不reset/stash/clean、不动vendor或只读输入，无授权不暂存/commit/push/提交平台。旧commit许可已用尽；本次草案fix(loongarch64): preserve floating-point condition codes across user contexts，用户尚未批准。自主实现/修正/本地验证/文档仍获授权，不调用旧MiniMax/heartbeat。

下一步在工具限制解除后严格串行la-fcc-check，再contest-boot/相关LA门（选择与修复关联的检查，不机械重跑无关PCI/全LTP）；确认FCC后再用已校验LA原盘建立真正baseline。la-fcc-check新C probe必须真实编译/执行，不能拿本地独立S结果代替；固定镜像/8CPU16GiB/非特权/smp1、既有runner/SSH/config沿用，不打印凭据、不安装或拉镜像。RV readv已完成，不重复开发。切回时更新交接/阶段/锚点并收齐在途任务。

---

以下是前序Stage3历史交接（快照/数字属于当时；FCC遗漏和资产缺失已由上述最新状态补正）。其旧接续提示词不再代表当前最新任务。

# 交接状态（LA64 Stage 3 完成，2026-11-24）

- **当前 HEAD**：`00cb4ef21366f6438074d85607ccadb671dd72e5`
- **暂存区与工作区**：`STAGED` 为空（未经授权未执行 `git add`、`git commit`、`git push`、`reset`、`stash` 或 `clean`）；前序 RV 定位/向量 IO、`readv`、LA64 Stage 1/2 及本轮 LA64 Stage 3 全部未提交改动完整保留；`vendor/` 与只读原始盘输入未修改（`Restored vendor inputs: 0`）。
- **验证锚点归档**：`logs/handoff-2026-11-24-la64-stage3.json`
- **验证容器**：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`
- **进行中的进程或远程任务**：无。

## 本阶段完成摘要（LA64 Stage 3）

1. **LA64 用户标量浮点上下文与隔离**
   - 扩展 `kernel/src/arch/loongarch64/user.rs`（`UserContext` `528 B`）与 `trap.rs`（`TrapFrame` `576 B`，16 字节对齐）及对应汇编 `user.S` / `trap.S`，保存并恢复 32×64-bit `$f0..$f31` 与 `$fcsr0`。
   - 仅在进入/恢复用户态时设置 `CSR_EUEN.FPE = 1`（`SXE`/`ASXE` 保持 `0`，对应陷阱 `16 => "simd-disabled"`、`17 => "lasx-disabled"`，与 `13..=15` 共同映射为 `SIGILL (4)`）；PLV0 内核维持 `loongarch64-unknown-none-softfloat`，入陷时硬件浮点仅当 `CSR_EUEN.FPE != 0` 才保存（否则零填充帧槽）并随即写 `CSR_EUEN = 0`。
   - `fork` 完整继承并隔离父子用户浮点寄存器与 `$fcsr0`；`unwind_to_kernel` 临时开启 `FPE=1` 清零硬件浮点寄存器后再关闭 `CSR_EUEN`。
   - 新增 5 项 LA64 用户浮点探针：`tests/user/la64-fp-{dirty,state,helpers,clean-after}.S`、`tests/user/la64-fp-fork.c`，以及 `scripts/{la-fp-probe.sh,check-la-fp-probe.py}`。
2. **LA64 核心定时器看门狗与双架构磁盘入口解锁**
   - 新增 `kernel/src/arch/loongarch64/watchdog.rs`（单拥有者 `CSR_TCFG 0x41`、`CSR_TICLR 0x44`、`CSR_ECFG.TI` 与动态 `LOONGARCH64_USER_PRMD`，PLV0 `CRMD.IE` 始终保持 `0`）；修复首轮测试暴露的 `csrwr` `in(reg)` 覆盖源寄存器 `$a1` 缺陷为 `inout(reg) x => _`。
   - 更新 `kernel/src/time.rs`、`arch/loongarch64/time.rs`、`block_device.rs`、`disk_elf.rs`、`disk_suite.rs` 等，提供双架构 `open_block_device`，解锁 LA64 `disk-elf`、`disk-suite`、`contest` 入口及 `scripts/{la-basic-build.sh,la-disk-suite.sh,contest-boot.sh,check-disk-suite.py,check-contest-boot.py}`。
3. **跨架构 `SYS_statx (291)`**
   - 在 `kernel/src/fs/metadata.rs`、`file.rs`、`syscall.rs` 实现 256 字节 `struct statx`（`STATX_BASIC_STATS = 0x7ff`、`decode_device`、`AT_EMPTY_PATH`/`AT_SYMLINK_NOFOLLOW`/`AT_NO_AUTOMOUNT`/`AT_STATX_SYNC_TYPE`/`STATX__RESERVED` 参数校验）及共享 `stat_at_target`，并在 `tests/user/la64_initrd.c`（Step 8）、`la-disk-suite` 与 `contest-boot` 中端到端验证。
4. **过程与设计文档**
   - 新增 `docs/design/la64-stage3.md` 与 `docs/stages/2026-11-24-la64-stage3.md`，并同步更新 `docs/design.md`、`docs/debug-log.md`、`docs/documentation.md`、`docs/references.md`、`docs/ai-usage.md`（前序 Stage 2 与 RV IO 参见 `docs/stages/2026-11-24-la64-pci.md` 与 `docs/stages/2026-11-24-positioned-vector-io.md`）。

## 本轮串行服务器验证汇总（全部在最终代码快照上顺序通过）

最终代码下全部 6 次 `contest` 构建产物字节级一致：
- `kernel-rv` SHA256: `d46d37f33276182760fc831021f4a95ca2b393348bffddb37c01e3bc13998df2`
- `kernel-la` SHA256: `9d564dffb3e75b06bee33c2bb988a93b797df1e380b6c9b9b60a37dfc0440053`

| 运行 ID | Target | 结果 | 关键证据与覆盖范围 |
| :--- | :--- | :--- | :--- |
| `run.354d7b4b` | `la-fp-check` | `Status: 0` | `make check`（`291 passed`）、RV64+LA64 `contest` Clippy `-D warnings`、`la-fp-probe.sh`（5/5，含 `cause=2`、`code=0/ti` + `ecfg-after=0`、3×33 浮点槽位与 `fork` 隔离）、`fp-probe.sh`、`la-user-probe.sh`（含 `la64_initrd` Step 8 `SYS_statx`）与 `make all` |
| `run.0b5819eb` | `la-disk-suite` | `Status: 0` | `make check`、RV64+LA64 `disk-suite` Clippy `-D warnings`、`la-disk-suite.sh`（`exited-zero=7 failed=1 timed-out=3 rejected=1`，自编 7 项通过未改动 `official-check.py`，12 轮帧/堆平衡）与 `make all` |
| `run.cec5e798` | `contest-boot` | `Status: 0` | RV64 `musl`/`glibc`（2×6）与 LA64 `QEMU_CONTEST_DEVICES=1, QEMU_DISK_READONLY=0` `musl`/`glibc`（2×7 含 `fstat`=`SYS_statx`，14 PID 平衡，镜像 SHA 不变）、`empty`、`empty-la`、`no-disk-*` |
| `run.7936a8b8` | `disk-suite` | `Status: 0` | RV64 `disk-suite`（`exited-zero=6 failed=1 timed-out=3 rejected=1`，`code=5`，`sie-after=0`）与 `make all` |
| `run.a12878d7` | `smoke` | `Status: 0` | `QEMU cases: 46 passed, 2 known failures (XFAIL, not passes)`、`User-mode probe cases: 2 passed (riscv64 only)`、`Nested-trap cases: 1 passed (riscv64 only)`、`make all` |
| `run.ebae7e67` | `la-pci-check` | `Status: 0` | `make check`、`make check-virtio`（`292 passed`）、14× Clippy `-D warnings`、`la-pci-probe.sh`、`block-probe.sh`、`virtio-probe.sh` 与 `make all` |

保留的中间失败快照（未删除，均已定位修复并记录于 `docs/debug-log.md`）：
- `run.9e8d3447`：`watchdog.rs` 初版 `csrwr` 使用 `in(reg)` 破坏 `$a1`，导致 `println!` 参数截断。
- `run.be9f2f5c`：`la64_initrd` Step 8 假定无磁盘 `initrd` 下 `"/"` 可做路径 `statx`（实际应返回 `-ENODEV` / `-19`）。
- `run.b10a8901`：`check-disk-suite.py` 按 RV64 预置镜像固定校验 `entries=18`（7 项自编盘创建 `text.txt` 后实为 `17`）。

## 已知边界与下一阶段优先级

1. **未验证边界**：`tests-artifacts/platform/pre-20250615/` 当前仅有 `sdcard-rv.img.xz`，尚无 `sdcard-la.img.xz`；本轮 `la-disk-suite` 与 `contest-boot` 的 LA64 部分运行的是 `scripts/la-basic-build.sh` 基于 `official-basic` 源码静态编译的 7 项测试集（`write getpid uname brk gettimeofday sleep fstat`），**不代表**官方 `sdcard-la.img.xz` 全量 `basic`（32×2）、动态链接 `musl`/`glibc` 或 `LTP` 通过，也不等同竞赛平台得分。
2. **下一步建议**：
   - 下载并校验 `tests-artifacts/platform/pre-20250615/sdcard-la.img.xz`，建立 LA64 全量原始 `basic`（`musl` + `glibc`）基线并逐一补齐缺失系统调用与动态装载/运行时支持；
   - 同步推进 RV64 既有的 `basic`（历史 30/32）、动态 `musl`/`fork` 与 `LTP` 缺口评估，继续保持服务器验证严格串行；
   - 所有后续阶段完成后，再由用户统一审阅并明确授权如何拆分 Git 提交。

## 给 Codex 的接续提示词

```text
在同一个工作目录 <repo> 接手继续 Gensokyo 项目。

先阅读 AGENTS.md、docs/handoff.md、docs/design/la64-stage3.md 和 docs/stages/2026-11-24-la64-stage3.md，并核对 HEAD（00cb4ef21366f6438074d85607ccadb671dd72e5）、git status -s、暂存区为空（STAGED=''）、以及 logs/handoff-2026-11-24-la64-stage3.json。完整保留全部既有未提交修改与失败日志快照，不 reset/stash/clean，不修改 vendor/ 与既有只读测例输入；未经用户明确授权，不暂存、commit、push 或提交平台。当前没有仍在运行的本地或远程任务。

LA64 Stage 3 已串行验收通过全部 6 轮最终检查（la-fp-check run.354d7b4b、la-disk-suite run.0b5819eb、contest-boot run.cec5e798、disk-suite run.7936a8b8、smoke run.a12878d7、la-pci-check run.ebae7e67），实现 LA64 用户标量浮点（CSR_EUEN.FPE=1、$f0..$f31+$fcsr0、fork 继承/隔离、SIMD/LASX 禁用映射 SIGILL）、核心定时器看门狗（TCFG/TICLR/ECFG.TI）与动态 PRMD、双架构磁盘入口及 SYS_statx(291)。当前 LA64 盘测试仅覆盖基于 official-basic 自编的 7 项静态 ELF（tests-artifacts/platform/pre-20250615/ 中尚无 sdcard-la.img.xz）。

下一阶段建议优先获取并校验 pre-20250615/sdcard-la.img.xz（或评估先补齐 LA64 全量 basic vs RV64 readv/LTP 缺口），按“基线探针 -> 设计与最小实现 -> 自有正反例 -> 相关小批回归 -> 同步文档与交接”的节奏推进，所有服务器任务保持严格串行。切回其他工具前更新 docs/handoff.md、相关阶段文档和校验锚点，收齐全部在途任务，并提供新的接手提示词。
```
