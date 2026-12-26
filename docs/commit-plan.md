# 提交拆分计划与执行说明（2026-11-24 历史归档）

> [!NOTE]
> **历史提交整理归档**：本文档保留 2026-11-24 对早期功能增量执行 13+1 笔逻辑拆分提交时的只读盘点与执行说明。截至 2026-12-26，全库已累计 **191 笔** Conventional Commits（详见 `git log` 与 [文档资产维护指南](documentation.md)）。

2026-11-24 发布整理更新：用户随后已明确授权按建议执行commit。当前HEAD为本提交序列末端（见git log），暂存/提交控制状态以[提交整理记录](stages/2026-11-24-commit-series.md)为准；下方“未提交/未授权/旧HEAD”保留为功能开发及最初盘点时的历史上下文。未推送，也未提交比赛平台。

用户本轮要求检查是否需要分几次commit。本文件是只读盘点后的拆分建议，不是暂存/提交授权，也不是已经生成并逐项验证的中间提交。HEAD仍main@0b3a76ab3c44ed50772bc764e69a880fef6eaae8，索引为空；没有commit/push/改历史。

## 实际情况

本轮实现前git diff --stat为61个已跟踪文件、3958新增/580删除；另有大量新文件（git status折叠vendor目录，不能把显示行数当文件数）。本轮times实现后的展开盘点为61已跟踪改动、193未跟踪实际文件，随后新增本轮文档，最终数会略增。未跟踪项包含81个vendor文件、13个config/vendor-hidden来源补全文件，不是全都内核功能。新增时钟模块/测试同样尚未暂存。

确实已积累多个完整机制，继续只积累而不整理会增加审阅/回退/工具切换成本。适合按真实依赖形成约13个逻辑单元，而不是挤成一个大commit，或按每次测试/修一行拆成提交次数。若提取时发现强耦合无法形成合理可构建边界，可合并相邻单元；以下数量不是评分目标。

## 建议顺序与具体范围

| 顺序 | Conventional Commit标题草案 | 内容边界与主要文件 | 已有功能证据入口（不是该未来commit已经测过） |
|---|---|---|---|
| 1 | build(fs): vendor RAM filesystem reference components | Cargo.lock/kernel/Cargo.toml的依赖及相应feature hunks；vendor/{axerrno,axfs_ramfs,axfs_vfs,lock_api,scopeguard,spin}、对应config/vendor-hidden补全、许可证/来源manifest | 2026-11-22移植基线/有界VFS阶段；组件双架构验证 |
| 2 | feat(fs): add a bounded writable root namespace | RAM节点/配额/开放后unlink/真实写入截断、Disk/Memory VFS适配、跨程序root overlay；fs/{ramfs,vfs,overlay}基础部分、file/fd与root启动策略相关hunks，persistent/writable探针及resource_accounting公共证据助手 | writable-files、root-namespace、bounded-vfs阶段及原basic盘 |
| 3 | feat(ipc): support pipes and resumable file waits | pipe.rs、FileOutcome与进程FileWaiting、原子pipe对分配/阻塞重试/EOF/EPIPE及清理；相关file/process/syscall hunks和pipe探针 | 2026-11-22-pipes与预算/死锁恢复 |
| 4 | feat(riscv64): preserve user floating-point contexts | RV trap.S/user.S/trap.rs/user.rs、架构无关UserEvent现场字段/断言、FP探针；其余后续syscall/accounting hooks不在此单元 | 2026-11-22-fp-context及原6 LTP首次启动反证 |
| 5 | feat(abi): support dynamic libc process bootstrap | AT_EMPTY_PATH、procfs meminfo、ioctl/亲和性/clock及raw fork TID/signal注册兼容；启动/解释器增量、signal.rs基础和相关ABI探针 | 2026-11-23-abi-compat |
| 6 | feat(fs): retain file ownership and descriptor metadata | uid/gid/mode/umask、chmod/chown、fcntl/共享status与独立FD flags，虚拟metadata适配与ownership-fd探针；不提前混入NOFILE限额 | 2026-11-23-ownership-fd |
| 7 | feat(mm): share file-backed pages across fork | mm/shared.rs、canonical RAM backing/inode lease、VM fork分流与同步可见性、ramfs/vfs/file后续shared hunks；shared-vm探针 | 2026-11-23-shared-vm |
| 8 | feat(task): manage process groups and supervised families | 真正supervisor PID、PGID/SID、组wait快照/kill选择/orphan回收、pid_max proc、任务身份发布及job探针 | 2026-11-23-job-control |
| 9 | fix(elf): release image buffers before running process families | 主ELF/PT_INTERP Vec所有权与阶段释放、OOM/peak/ForkFailures诊断、36并发ELF反例；保留Antigravity贡献披露 | 2026-11-23-elf-lifetime |
| 10 | feat(random): implement bounded getrandom requests | random_io.rs、trusted boot流/计数边界、RandomWaiting与无seed行为、random探针/DTB夹具；LTP profile/report通用小批机制 | 2026-11-23-getrandom |
| 11 | feat(task): enforce inherited NOFILE limits on descriptor allocation | task/resource.rs、Task限额/163/164/261、FD limited API/open-pipe-dup约束及NOFILE profile/探针 | 2026-11-23-nofile |
| 12 | feat(task): replace process images transactionally on execve | exec.rs、prepare_image候选复用与argv/env、成功FD/signal/thread/context切换、executed/setpgid权限、exec输出静默及exec探针 | 2026-11-23-exec，原basic各29/32 |
| 13 | feat(task): account user and system CPU time for times | task/accounting.rs、cpu.rs、Rust入口/陷入边界采样、times153/USER_HZ、wait子累计与fork/exec语义、times探针 | 2026-11-24-times阶段最终记录 |

每个单元同时带自己的设计/阶段/必要注释与本单元AI/来源/index增量。README、handoff、debug/AI/references/documentation等共享文档需按该单元最终真实状态提取hunks；不能提前挂不存在文件链接或把后续29/30项结果写进早期提交。首个包含公共report助手的单元需带其真实必要测试，之后避免复制工具。第一次平台导出分析/流程文档可随对应工程证据单元归并，不能遗漏。

## 为什么不能按整文件直接git add

process.rs/file.rs/syscall.rs/user_elf.rs/fd.rs和task/mod.rs叠加了多轮功能；ramfs.rs也包含后来MAP_SHARED backing。现在按文件归组会把后续exec/NOFILE/共享页依赖带进早期提交，得到不可解释或不能构建的中间树。需要在获准后，从保留的当前全量快照提取有依赖顺序的补丁，逐组核对差异和构建；不在当前树reset/stash/clean，不覆盖未知变动，不用git add .。

历史dirty归档与日志能证明当时功能阶段的实际状态，但不能直接当未来新拆commit的验证结果。拆出任一不同中间树时应执行匹配的检查；提交正文区分“当前中间树实际验证”与“历史功能证据”。若无法可靠还原某条边界，合并相关单元比伪造一次可构建/测试历史更诚实。

## 发布前必须完成的具体审阅

- 明确用户批准的范围；查看该次实际diff/index，独立审查来源/许可与AI范围。索引当前为空，未批准不自动开始暂存。
- 全部来源补全是包内源码/许可证，不能漏掉而导致过滤后的vendor不完整；也不能误把个人remote.env、凭据、*.private、logs、tests-artifacts、target、内核二进制/原盘带入。现有ignore只是第一道筛选，实际暂存内容仍须逐项审查。
- 每个commit正文写目的、关键变化、实际命令/快照/结果和限制，明确未执行检查；作者/AI归属按真实贡献，不把历史过程拆分成虚构的独立开发/验证次数。
- 最后一组保留最终全树回归与交接。git push与比赛平台提交也需其范围授权，不随commit自动推送。

执行更新：用户随后授权按建议commit，本次按上述13个逻辑单元提取真实检查点、独立核验中间树并整理本地提交，见提交整理记录。以下旧盘点数字/未授权说明保留历史上下文；不代表已获push或后续新阶段授权。


最终收口：13个逻辑单元已经提交，并追加1个权限/记录提交保留8个现有Linux执行位；详见[提交整理记录](stages/2026-11-24-commit-series.md)。未改内核内容，未推送。
