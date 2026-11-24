# 跨工具实时检查点

2026-11-24 发布整理更新：用户随后已明确授权按建议执行commit。当前HEAD为本提交序列末端（见git log），暂存/提交控制状态以[提交整理记录](stages/2026-11-24-commit-series.md)为准；下方“未提交/未授权/旧HEAD”保留为功能开发及最初盘点时的历史上下文。未推送，也未提交比赛平台。

最后更新：2026-11-24，Codex times/CPU记账阶段已验收，现按授权整理为13个机制/依赖提交及1个权限收口提交。无在途本地/远程任务、无待恢复/人工输入。原basic匹配checker两组各30/32（上轮29），times新增通过，剩mount/umount。282 host/四Clippy与times/exec/job/ABI生命周期/FP、core六原LTP主体TPASS/exit0保持；非官网成绩。提交清单与本次验证见[提交整理记录](stages/2026-11-24-commit-series.md)；未推送。

## 接手规则与权限

- 同一工作树WSL /home/kikun/Competition/core/Gensokyo（Windows \wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo）。先读AGENTS、本文件、最新阶段及相关设计，核对HEAD、git status和实际diff（含未跟踪文件）及交接后的新变动；不要只clone远程。
- main，HEAD为提交整理记录中的最终第14个收口提交，完整hash用git rev-parse HEAD核对；原功能开发基线为0b3a76ab3c44ed50772bc764e69a880fef6eaae8，阶段日志的dirty状态属于当时。禁止reset/stash/clean/覆盖未知文件，保留vendor/隐藏输入备份/分页堆/FP与其他工具成果。
- 用户授权自主实现、定位、修复、服务器验证与文档；不依赖MiniMax，不恢复旧AgentHub/heartbeat或新建委派目标。一次只有一个工具写工作树，服务器任务串行；本轮无需重新请求已有实现授权。
- 本次13个逻辑单元及其发布闭包/权限收口已获commit授权，执行完成后即耗尽该范围；后续新工作与push/改写历史/平台提交仍需相应授权。旧发布许可不自动延伸。未提交不阻断实现，保留可审阅diff和Conventional Commit草案，不git add .。
- 每阶段维护设计、debug、AI使用、来源、索引及本文件。失败/unknown/XFAIL保留，不把dirty归档或旧HEAD当已提交被测版本，不把源码自测/TPASS/exit0当官网分数，不改写AI贡献为开发者独立掌握。
- 切出前收齐运行任务。若必须带任务切出，记原run/session与只观察方法，不重复启动或因结果不确定新发替代。无在途时明确写无，文档改动不重复无关内核检查。

## 前序接手复审（保留贡献）

Antigravity完成[ELF生命周期](stages/2026-11-23-elf-lifetime.md)：诊断vm-metadata1，释放原main/PT_INTERP Vec后再入Family，36并发子反例及原六LTP全主体TPASS。Codex已实际审查Program只含owned Vec/标量、映射/auxv/stack与错误RAII、PreparedImage只有Space+入口，六最终run默认产物SHA全部d01a7b2…/72760cc…，亲读dbecaa2c失败水位与f3886909修后峰值。未把Antigravity工作写成自己实现。

此前ownership-fd/shared-vm/job-control/FP/ABI/root/pipe成果继续保留；阶段记录是历史证据，不因本轮更新删除。旧logs/officer是更早平台导出且hash不全，不能当当前分数。

## 本轮完成的机制与实际修改

[CPU记账设计](design/cpu-accounting.md)、[本轮完整证据](stages/2026-11-24-times.md)。新增库task/accounting.rs原始tick账本/纯采样状态机、RV cpu.rs单hart数值session；不新增unsafe/改汇编/Context布局。架构user进入/恢复与Rust用户trap handler边界区分U/S，Family选中开始、事件服务完毕结束；调度/阻塞与其他任务区间不计，完成的重试服务计S。Rust与sret/陷入之间存在保存/恢复的小量归属误差，SBI/QEMU主机时间不单独扣除，不是完整Linux vtime/SMP。

raw153写4×i64的tms，NULL只返回从Clock.start任意过去原点的USER_HZ100时间，输出完整检查/EFAULT；原始tick累加后才量化，AT_CLKTCK同一常数，溢出有界。Task持own/children，fork子零、exec留、zombie存；wait消费后转移own+已wait后代一次，包括status copyout EFAULT，重试ECHILD不重复。未wait孤儿由supervisor回收不会计回旧父。

当前nanosleep是S态主动轮询，实际CPU耗时计S；不能把它当阻塞睡眠不耗CPU。未实现getrusage/process CPU clocks/CLONE_VM线程组或精确IRQ/SMP记账。Task新增32B×64=2048B，36子peak1078896符合增量、堆上限仍2MiB。

新增tests/user/times.c、times-probe/checker、固定times-probe（局部）与times-check（阶段门），未引入依赖。已有exec/NOFILE/ELF/FP/shared等成果保留；Antigravity ELF贡献见前序说明与各历史阶段。

## 最新实证（dirty快照）

| run | 源码归档SHA256 | 结果 |
|---|---|---|
| run.8d468175 | ed5ad8bc602043fd99840a7a95a1d2523035fa30626db0955256c4da95275ba8 | 282 host、默认/contest双Clippy、times/exec/job/ABI生命周期/FP、双构建通过 |
| run.6fd90edc | 2a124e1a1ced50bb5eeca823f7c8f5eb34248dd1f9f67b9dc0b471811c90b5d1 | 原盘66尝试64exit0/2非零；adjudication-cd91456f各30通过/2失败 |
| run.062bb344 | 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4 | core六原LTP主体TPASS/exit0、资源平衡/integrity[] |

全部task/fetch0、lease清理，之后只有文档改动。三run独立默认RV12c9f4b9d19c1ff949f7c495223d48bf842a72dfbd491397b55e1b4090569e34、LA a3461e013eb5a99144d3ec48afa5c947587318f24b856a833f9b305864998293一致。原运行基线是0b3a76ab…，其dirty源码验证证据与本次提交映射见提交整理记录。

- times-probe.fxL3ELhP五marker、exit0/unknown0、children3/reaped4，frames260926→260926/live0、namespace完整HeapStats相等；busy用户增长/S轮询分流、阻塞父不计子工作、fork零/zombie未wait零累计、wait EFAULT消费一次、后代累计与exec保留、跨页输出哨兵都实际断言。原times程序很短，四字段均0是100HZ截断；不能用原basic字段0来证明机制，也不能把自测当评分。
- 原盘platform-probe.t3Ydrxie匹配source/checker HEAD4b40ee92e8b594fb20e3957ebc2f79ad43aca538，经adjudication-cd91456f times accepted/unknown0，剩mount/umount。无fault/timeout/reject/integrity问题、所有资源平衡/原盘前后不变、namespace完全回收；判定器exit1是剩余失败，非官网分数。
- core ltp-probe.AqszKnmy两getpid各100条TPASS，其余各1；exit unknown0、其余count3/first103/last227。not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false保留。core probe3a2bee26a6393770ed394c673ee8497e95d9bf48ab6b47004948bd5256352b2e、subset前后3558d1973fb624a56a57a046df9e73596a2b6803854531591aa3d195bf8cf1d0，与默认产物不混用。random十项沿上轮NOFILE结果，本轮未重跑；没有全LTP/全smoke/LA用户/PCI，known LA NX XFAIL旧证据保留。
- WSL Python29全过（logs/times-regression.log）；源码审查/转换host tests不冒充逐点故障注入或性能基准。

## 提交盘点与下一阶段

用户本轮要求“检查是不是需要commit几次”，没有给新的具体提交范围许可。索引为空，工作区确实积累了多轮机制；docs/commit-plan.md建议约13个逻辑单元（依赖来源→VFS/root→pipe→FP→ABI→ownership→shared→job→ELF生命周期→random→NOFILE→exec→times），含范围/历史证据/共享文件提取与每组构建要求。不能直接整文件分组、不能拿历史dirty归档冒充将来拆分后commit的测试，强耦合边界必要时合并；未真正构造/验证中间提交，本次随后已获用户授权，13个逻辑单元已整理提交，实际清单与新验证见提交整理记录；没有push/平台提交。原草案仍保留历史盘点说明。

下一轮可扩大原LTP少量profile以实证定位真实新阻塞，或先审mount/umount原源与真实设备/VFS约束；不能空返mount成功凑32。LA用户/PCI仍是独立主线。保持定向→相关→core→里程碑，不每次完整LTP。times已完成本轮边界，不重复实现或把墙钟进程年龄当CPU时间。

## 服务器与切回

固定镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58；8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2，guest1GiB/smp1，RV MMIO/LA PCI。既有config/remote.env/WSL SSH复用，不打印凭据、个人连接参数、另提取Xshell认证、不安装/拉镜像/改全局环境/清证据。

Windows临时native runner必须给实际UNC -ProjectPath；exec-accept/ltp-nofile/ltp-random/ltp-probe/platform-probe用-AssetRun run.adadeec1仅复用已校验资产。-RecoverRun只观察/取回指定原run，不能重复不确定任务。所有新任务现已结束，临时lease均清除；无待恢复/人工输入。

切出时更新本文件、收齐任务并给一句指向本文件的接手提示；切回时先查交接后diff和真实证据，不重新从已完成阶段开始。Conventional Commit草案在最新阶段记录，尚未授权执行。
