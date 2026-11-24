# 跨工具交接检查点

最后更新：2026-11-23，Codex本轮进行中。进程组/会话、真实kernel supervisor、组wait与sig0/SIGKILL首轮已通过；原LTP停点推进至pid_max，现补齐只读真实上界与杀死阻塞pipe的反例。run.d6b60f8a最终门已通过并收齐。当前服务器任务run.9c0f06be（六项LTP），本聊天exec session7277尚待收齐；只观察该任务，不启动替代。详见stages/2026-11-23-job-control.md。下列“当前动态检查点”的共享阶段是上一安全边界，待本轮全部结果收齐后整体更新。

## 接手与交回协议

1. 使用同一工作树：WSL `/home/kikun/Competition/core/Gensokyo`；Windows `\\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。先读根 AGENTS.md，再读本文件、最新阶段与相关设计；核对 git status、HEAD、实际diff（含未跟踪文件），区分本次交接后新增的改动。不要只clone远程：大量最新成果尚未提交。
2. 用户已经授权自主实现、调试、服务器测试与文档维护；不依赖MiniMax。不要恢复旧AgentHub/heartbeat、创建新的委派目标或重新索取已有实现授权。Git提交仍逐次授权：本轮新改动没有commit/push许可，禁止擅自暂存、提交、推送、改写历史或提交比赛平台。原候选发布授权不自动延伸。
3. 一次只有一个工具写工作树；接手时先确认没有另一方仍执行的工作。进度说明写清正在做什么，保留所有已有改动，不reset、stash、清理未知文件或覆盖未读成果。若发现本文件之后有新改动，先审查，而不是恢复到本文件描述的旧状态。
4. 每完成可验证阶段，就更新设计、debug-log、AI使用、来源与阶段索引，并同步更新本文件的检查点。不要等额度耗尽才写。没有改动/新问题时不重复无关回归；单失败→相关机制→核心→里程碑，不每次全跑LTP。
5. 切出前停在安全边界：不再启动新任务；收齐正在运行任务的真实结果。若必须带着任务交接，写清工具/进程ID、原run ID、最后输出、如何只观察原任务，不能重复启动或把未完成说成完成。不能因聊天结束删除证据。
6. 交回时更新下列动态区，并给用户一小段提示词指向本文件。区分亲自观察、上一执行者报告与未验证推断；不将AI工作描述为开发者独立掌握。新接手者继续承担架构、错误/回收、实际证据与文档兜底。

## 当前动态检查点

### 代码、权限与贡献

- main，HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8，暂存区为空，大量既有修改/未跟踪成果及本轮代码都尚未提交。没有新的commit/push或官网提交授权，不自动暂存、改写历史或发布。不要只clone远程、reset/stash/清理未知文件。
- 先前RAMFS/VFS/root/pipe、Antigravity FP/ABI/proc/信号登记和Codex上一轮ownership-fd均保留。前序复审证据见stages/2026-11-23-ownership-fd.md；本阶段由Codex独立实现/审查/验证/文档，不将AI贡献改写为开发者独立掌握。
- 本轮修改mm/user.rs、user_vm.rs、mod.rs，新mm/shared.rs；RAMFS FileData/page lease；file.rs共享mmap分支；user_probe.rs的OOM反例；新shared-vm.c/shared-probe.sh/check-shared-probe.py和两个固定运行器任务；设计/过程/来源/AI/索引/本检查点。已有未跟踪vendor/config隐藏备份等仍须保留。

### 已验收机制与架构边界

- 新增真实RAM文件MAP_SHARED：首个共享请求将可搬迁Vec转换为独立size=align=4096的canonical堆页，fd读写、同文件别名与fork继承使用同一payload。堆是启动时预留identity RAM，不擦除FramePool生命周期、不共享含allocator元数据的Vec页、不把shared复制成private。Rc/NonNull/UnsafeCell与唯一hart/SIE0/无user borrow约定支撑安全性；详见design/shared-vm.md。
- UserFrame区分private pool owner/shared inode lease，private仍eager copy；候选页表事务失败保留旧root/bytes/permissions。共享权限上限来自原fd O_RDWR与VFS可写，read-only映射不能mprotect升级写。
- 共享lease保留旧inode，close/unlink不撤销映射，同名新建不同；PROT_NONE/整页EOF保留记录和fork克隆都保留lease。整页EOF无leaf并SIGBUS，尾页零初始化、fd以逻辑EOF为界。
- 本阶段没有reverse mapping，因此任何存续lease下改变EOF（truncate/扩展write）明确EBUSY，不静默留下旧PTE；同长度允许，最后lease后可截断扩展并清零。无shared-anonymous、lower/proc shared cache、磁盘写回、msync、完整mapped-write时间戳、多hart并发。原未知flags拒绝也非完整Linux行为。
- shared canonical缓存按inode持续计payload quota，额外allocator/Rc开销纳入最终完整heap审核；FramePool逐程序守恒保留，namespace最终Drop必须恢复完整HeapStats。
- 前序仍有：immutable root credentials，真实RAM chown/chmod及基本fcntl；SIGPIPE pending纠正但无完整caught handler/rt_sigreturn；完整FP f0–f31/fcsr保存与fork；无CLONE_VM/futex/exec/真实初始父进程。LA仅构建公共库，无LA用户/PCI，known NX XFAIL保留。

### 最新实际结果

- 原始pre-20250615 RV盘匹配原checker：musl/glibc现在各27通过/5失败，较前序各25/6/1新增mmap、munmap通过，无用户fault；剩execve/getppid/mount/times/umount。不是官网成绩。旧源适配夹具本阶段未重跑，不混用它的24/7/1。
- 新shared用户探针、原VM、user/nested、process及双默认构建通过；261宿主及默认/contest双架构Clippy通过。父子/别名/fd实际共享，private隔离；权限拒绝、EOF SIGBUS、unlink/close/重建/部分unmap、map/unmap tableOOM回滚与最终回收均观察到。
- 六项原始LTP（exit01/getpid01/getppid01×musl/glibc）：两exit01仍TPASS/exit0；四getpid/getppid均越过MAP_SHARED，现tst_test.c:1650 TBROK setpgid(0,0) ENOSYS，未进入主体。glibc278 getrandom fallback保留；其他unknown与cleanup227不掩盖。观察器not_adjudicated/ltp_pass_count=null，六项资源平衡、integrity[]。
- 没有重跑全LTP/全smoke或LA用户态。全部任务已经结束，无待恢复/进行中ID。

### 关键证据（dirty源码归档，非commit）

详见stages/2026-11-23-shared-vm.md。完整命令、输入与原日志均在忽略logs/remote下，不清理。

| run | 归档SHA256 | 结果 |
|---|---|---|
| run.f147ed90 | 6f47f19a09172cecfaa44196e39e123a21d1d3a0824d41bcdf0039f9b3865f36 | 261宿主/四Clippy通过，探针误用未实现pread64(67)失败；后续未执行，失败保留 |
| run.45c98070 | de13c4ac8e7c9df25e7edf1f635a47d7af16dee5f84f82fa03fbeedbbcffa68f | 修正为既有seek/read/write后shared、VM、user/nested、process、双构建通过，task/fetch0 |
| run.ef719c25 | aa116985c728144ee46da5c4bed31a59afcfc0ec785d7e3e9a4ebb807768c68c | logs/ltp-probe.I3OAUpBB，六项原ELF；四项新停点setpgid，task/fetch0不是LTP主体通过 |
| run.eb8bdf32 | c1189121b7d5a1b0a434cc4da959753e7586d54666557fb73a8ea9984982d900 | logs/platform-probe.mfI763UK，66尝试62exit0/4非零，整盘不变；adjudication-c413fb34原checker各27/5，判定器exit1保留失败 |

- 最后默认RV SHA ad1ae7c548d3b6e040cec1df50b90fc3931894bc97ce9836b3e631cabeb28d74；LA55cd3c11ec2fd9d196d3cf1e576eb17035fb66c252c7d759a6f3d329f85eb470。前机制/LTP恢复默认RV56cf4c548a15b95d38018cfa1c1506e05303abc6cbb14841dc18e1b959450498，与最后run仅源码注释/文档差异，debug行信息变化，分别登记。
- LTP真正被测probe SHA87fce9c19208f95dfc43f32536edaba53fb7d700114acf16075a650148ea2f64，subset盘前后7dc8e33b6e2129a69589de8733b08a135960de66b7299b9187e7e654eb0b7c5a，临时probe计划/lib原字节别名保持前阶段方式，非官网全环境。
- 原压缩资产2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087，原4GiB盘95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8。原source/checker HEAD4b40ee92e8b594fb20e3957ebc2f79ad43aca538。
- 旧logs/officer是早期19基线导出，原kernel/image hash不全，不能当当前27分或当前官网结果。

### 下一聚焦阶段

1. 先读design/shared-vm.md与阶段记录，核对本轮源码及dirty状态；当前共享实现已验收，不要重新开始MAP_SHARED或重复同一服务器任务。
2. 实现真实进程组ID/setpgid/getpgid等及必要的进程生命周期语义，不能对setpgid(0,0)空返成功。重点核对fork继承、pid/group存在性、退出/孤儿、错误条件，以及kill/group信号尚缺时的明确边界。四项原LTP停在此处，cleanup msync227未知与其他unknown单列，不能只按last-call猜根因。
3. 用自有反例验证同族组归属/错误/回收，然后重跑同六项LTP。后续pid_max/getrandom/初始父进程/exec按新日志推进；LA用户/PCI仍须单独主线，勿无限只补框架。
4. 每阶段同步设计/debug/AI/来源/索引/本文件，保留源码快照/原日志和失败。未授权commit不阻断实现，保留Conventional Commit草案；本轮草案见阶段文档，不捆绑既有分页/堆及其他工具全部改动。

### 运行器与服务器约束

固定学校镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58；容器8CPU/16GiB/offline/非特权，nightly2025-05-20、QEMU10.0.2；guest1GiB/smp1，RV MMIO/LA PCI。用既有私有config/remote.env和WSL SSH，不打印凭据、另提取Xshell认证、安装/拉镜像/改全局环境或清理证据。

scripts/remote-native.ps1/remote.sh登记shared-check/shared-probe；LTP/原盘仍native入口，-AssetRun run.adadeec1仅复用已核验资产，-RecoverRun只观察/取回原结果。原任务不确定时禁止新启替代。临时runner在本机临时目录执行完删除，不修改原SSH权限。只改文档不重跑无关内核回归。

## 下一次交回时必须更新的字段

请按事实覆盖上面的动态检查点，旧阶段证据放入独立阶段文档保留；至少写：

- 最后工具/日期、当前HEAD/分支、dirty/暂存状态、本轮修改与未跟踪文件；是否有明确范围授权的commit/push及其实际结果。
- 已完成机制、实际diff/关键调用路径审查、设计取舍、不变量、错误/回收/unsafe与双架构边界。
- 每次有效run ID、源码归档SHA、实际命令/配置/镜像、通过/失败/超时/未运行及完整日志；区分组件/源夹具/原始盘/官网和LTP启动/主体结果。
- 仍存在的失败/否定结论、尝试过但未采纳的方法，下一件聚焦任务及其验收条件。
- 进行中的进程或远程任务和只观察方法；若没有，明确“无”。没有执行过的事项不能填已验证。
- 同步更新docs/design、debug-log、ai-usage、references和documentation索引；不得改写上游/其他工具贡献为自己或开发者独立完成。

给用户的回传短句可以统一为：

> 请在同一Gensokyo工作树继续。先读AGENTS.md和docs/handoff.md，核对当前diff及交接后的新变动，再接续其中下一阶段。不要回滚未提交成果，不自动commit/push，不重复启动已进行的远程任务。此次交接后的补充：〔填写本轮实际结果或必须由用户处理的事项〕。
