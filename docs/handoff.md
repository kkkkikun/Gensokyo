# 跨工具实时检查点

最后更新：2026-11-23，execve阶段进行中，当前唯一远程exec-accept run.d20f013f（本地exec session83311）须原任务收齐、不得重复启动。此快照在静默修正之前：原盘run.d3997e66实际exec成功，但原checker已证明bootstrap诊断污染用户输出，passed1/3，不能称basic新增通过。本地已修prepare_image exec静默/自有输出边界，并分类ELF NoMemory与去掉段重叠检查分配；尚待最终验收，见[exec阶段](stages/2026-11-23-exec.md)。下方NOFILE为上一安全检查点。未暂存/提交/推送。

## 接手规则与权限

- 同一工作树WSL /home/kikun/Competition/core/Gensokyo（Windows \wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo）。先读AGENTS、本文件、最新阶段及相关设计，核对HEAD、git status和实际diff（含未跟踪文件）及交接后的新变动；不要只clone远程。
- main，HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8，暂存区为空，大量历史及本轮成果未提交。禁止reset/stash/clean/覆盖未知文件，保留vendor/隐藏输入备份/分页堆/FP与其他工具成果。
- 用户授权自主实现、定位、修复、服务器验证与文档；不依赖MiniMax，不恢复旧AgentHub/heartbeat或新建委派目标。一次只有一个工具写工作树，服务器任务串行；本轮无需重新请求已有实现授权。
- 未获本阶段具体Git/平台授权：不git add/commit/push/改写历史/提交平台。旧发布许可不自动延伸。未提交不阻断实现，保留可审阅diff和Conventional Commit草案，不git add .。
- 每阶段维护设计、debug、AI使用、来源、索引及本文件。失败/unknown/XFAIL保留，不把dirty归档或旧HEAD当已提交被测版本，不把源码自测/TPASS/exit0当官网分数，不改写AI贡献为开发者独立掌握。
- 切出前收齐运行任务。若必须带任务切出，记原run/session与只观察方法，不重复启动或因结果不确定新发替代。无在途时明确写无，文档改动不重复无关内核检查。

## 前序接手复审（保留贡献）

Antigravity完成[ELF生命周期](stages/2026-11-23-elf-lifetime.md)：诊断vm-metadata1，释放原main/PT_INTERP Vec后再入Family，36并发子反例及原六LTP全主体TPASS。Codex已实际审查Program只含owned Vec/标量、映射/auxv/stack与错误RAII、PreparedImage只有Space+入口，六最终run默认产物SHA全部d01a7b2…/72760cc…，亲读dbecaa2c失败水位与f3886909修后峰值。未把Antigravity工作写成自己实现。

此前ownership-fd/shared-vm/job-control/FP/ABI/root/pipe成果继续保留；阶段记录是历史证据，不因本轮更新删除。旧logs/officer是更早平台导出且hash不全，不能当当前分数。

## 本轮完成的机制与实际修改

见[NOFILE设计](design/nofile.md)及[完整阶段证据](stages/2026-11-23-nofile.md)。新增task/resource.rs真实soft/hard，Task按值持有，fork独立复制，zombie保留至reap；Files每次读取当前soft，FD表不重复存限额。raw163/164/261统一服务，输入先copyin、定位目标、验证/提交、旧值copyout；旧值输出EFAULT保留已成功修改，不能笼统说所有错误回滚。root权限只支持固定128以内，其他resource仍固定只读，非完整capabilities/rlimit。

用户open/dup/fcntl/dup3/pipe全部按FD数字上界分配，不按打开数量；已有高FD保留且可用，open创建/截断与pipe两端在容量不足时不产生副作用。F_DUPFD参数按unsigned int、minimum越界EINVAL、dup零限额EMFILE、dup3越界EBADF。64任务新增1024B实际堆成本，ABI并发36子peak1076848仍在原门内；无新unsafe/asm/Context变化。

新增tests/user/nofile.c、scripts/nofile-probe.sh/check-nofile-probe.py、固定nofile-check/ltp-nofile任务和单失败profile；4新增host反例。文档由Codex根据源码/原日志撰写，不改写Antigravity贡献。前序getrandom/ELF实现及历史失败记录保留。

## 最新实证（未提交源码快照）

| run | 源码归档SHA256 | 结果 |
|---|---|---|
| run.c8cd86e0 | 165c8e658f3a370340a518e756d1b9f491ab03b54d9a9afc137f6295bd932933 | 275 host、四Clippy、NOFILE/ABI+ELF/FD/pipe/job、双构建通过 |
| run.c8600d8a | c0dc665cdb0a035eaa665eeca3904e6d423a086aad69565a90d366c79bbb24dc | nofile单失败批两原getrandom04 TPASS/exit0 |
| run.c7eef248 | 5f4451ef65219cfba9c86320e3b0f1ae5f8dc9df1870d4603e9beeb7553b4af5 | random十原ELF全部主体TPASS/exit0 |
| run.5386a6b3 | 125da5c53391d3e61d9dd7f235a55961c0d529786c814ac422fc469c786ed34b | core六原ELF全部主体TPASS/exit0 |
| run.57bae3e7 | 40cae0a2481aaa078f92185adeea2ceab606995a994fbf27b4825eda584ef79a | 原basic66尝试62exit0/4非零；adjudication-d609fed8各28/4 |

所有task/fetch0。默认恢复产物五run一致：RV e83e43a27e6741fca60fad44315433134c675b4ce9175f2234e61992f14d629d，LA fafb487e2403793e81b24f205841de9e5f37cb185fbe713f83c3515b1c49db1c。三LTP probe为3f6c876cbe535982e129fc4071389140236d240effb3c93be743b93a0b12a67c。详细输入/盘SHA、命令与日志在阶段记录；HEAD不是dirty被测版本。

16个不同原LTP按core六+random十计算，nofile两项与random重叠，不能计18。全部资源平衡、integrity[]，但现代框架仍unknown first103/last227（exit两项unknown0），ltp_verdict=not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false。保留setitimer/清理等未支持边界。没有全LTP/本轮全smoke/LA用户或PCI实跑，known LA NX XFAIL旧证据保留。

原basic两组各28/32，execve/mount/times/umount仍失败，原盘前后不变，完整namespace HeapStats回收平衡。不能把LTP主体TPASS或离线checker当官网成绩。

## 建议下一聚焦机制

NOFILE缺口已解决，不重复实现或无依据重跑同批。优先评估basic execve：先设计事务式候选Space装载与失败回滚、有界path/argv/env、解释器链、成功后CLOEXEC与信号/上下文切换，同PID/NOFILE/PGID/SID保留；审查exec-child setpgid EACCES标记及FP入口。当前未开始实现，也未声称选定全部语义。也可依据扩展原LTP的新失败选择机制，不能空返timer或伪造CPU accounting。LA用户/PCI仍需独立主线。

提交草案：feat(task): enforce inherited NOFILE limits on descriptor allocation；具体说明见阶段记录，尚无本阶段提交授权，继续保留unstaged。

## 服务器与切回

固定镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58；8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2，guest1GiB/smp1，RV MMIO/LA PCI。既有config/remote.env/WSL SSH复用，不打印凭据、个人连接参数、另提取Xshell认证、不安装/拉镜像/改全局环境/清证据。

Windows临时native runner必须给实际UNC -ProjectPath；ltp-nofile/ltp-random/ltp-probe/platform-probe用-AssetRun run.adadeec1仅复用已校验资产。-RecoverRun只观察/取回指定原run，不能重复不确定任务。所有新任务现已结束，临时lease均清除；无待恢复/人工输入。

切出时更新本文件、收齐任务并给一句指向本文件的接手提示；切回时先查交接后diff和真实证据，不重新从已完成阶段开始。Conventional Commit草案在最新阶段记录，尚未授权执行。
