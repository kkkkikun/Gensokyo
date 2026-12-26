# 首次可提交版本验收（2026-11-22–23 历史归档）

> [!NOTE]
> **历史里程碑归档**：本文档记录 2026-11-22 至 2026-11-23 筹备项目首个有限功能提交候选时的验收清单与早期限制。截至 Phase 39（官网 Run 22 `74aaec8`，2026-12-26），双架构全 24 组已全部打通，功能分 `2094/2094` 全满分、官网总分 **`2815.1168`**，最新交付材料与验收状态请见 [README](../README.md) 与 [操作系统设计与分析文档](final-design-report.md)。

11/23最新未提交组合已完成所有权/FD、FP/ABI相关门及原盘两组25/32收口，LTP四项共同停在真实MAP_SHARED框架结果区。记录与提交草案见stages/2026-11-23-ownership-fd.md；不以旧发布许可自动暂存/推送，也不把旧独立过滤交付门冒充本轮候选验收。

当前未提交工作树原盘RV两组各25/32，见[pipe验收](stages/2026-11-22-pipes.md)；LTP仅启动探针且6项均FP启动fault，LA用户/exec等仍缺。之前发布授权与独立交付门不自动覆盖新改动，不能把旧候选视为已发布的25项版本。

最新未提交工作树已达固定原盘RV两组各24/32，见[增量命名空间验收](stages/2026-11-22-root-namespace.md)。下表和首次发布授权对应之前的0b3a76a候选（19项），不能据该授权自动提交新改动，也不能把旧独立过滤源码验收冒充本轮新快照。新一轮提交前仍需审阅具体diff、文档/来源与相应交付门，并获得范围授权。

2026-11-22发布进展：用户已明确授权本轮候选逻辑拆分commit/push及试测，身份/远程仅本项目设置；具体提交和官网结果分列见[发布记录](stages/2026-11-22-publication.md)。此前“未获授权/未提交”仅对应当时阶段，不能覆盖后续实际状态。

目标是按去年规则准备一次真实、有限功能的初步代码提交；不把它扩写为全部basic/LTP或本届参赛资格、材料和成绩已完成。依据为本项目旁的 `ref/doc/初赛提交注意事项.md`，已直接阅读。它允许跳过测试，要求源码离线构建双ELF、识别无分区ext4测试盘、按组协议串行执行及结束关机。原记录保存在 [阶段历史](stages/2026-11-22-readiness-history.md)，其中“最新”仅指各自快照。

| 原要求或用户约束 | 当前直接证据 | 结论/边界 |
| --- | --- | --- |
| 根目录make all产生kernel-rv/kernel-la ELF | Makefile默认contest；run.765dfce0独立过滤树、空target离线双构建，ELF ET_EXEC及机器243/258 | run.ab4c57bf独立产物原盘及双启动也通过 |
| 不依赖隐藏路径，第三方源码随项目构建 | 903非隐藏输入、备份精确恢复原vendor校验元数据、18项Linux契约；11包版本/许可见references.md | 源码闭包与公开Git可见文件清单已审；dirty仍不是已提交 |
| 原始ext4预编译测试盘 | run.33d22ddc，固定pre-20250615资产/原始4GiB盘hash前后一致，真实66程序 | RV原盘真实执行；不是重编译替换程序 |
| 串行执行与组协议 | 同次启动basic-musl/glibc顺序、真实用户输出、66次平衡；run.9ed8e4b2验证配置选择/空盘/无盘/双启动 | 当前仅选择basic；没有shell/其余测试组调度 |
| 结束主动关机与失败隔离 | 原盘正常shutdown；坏程序/子fault后继续；process/resume预算探针 | 用户族有截止；没有任意S态抢占保证 |
| 测试允许部分跳过，不虚构输出/分数 | 两组各19 passed/12 failed/1 fault，匹配tag checker、通过项exit0/unknown0/资源平衡 | 不声称平台得分；LA官方0、LTP未运行 |
| LA内核 | 默认双ELF、run.9ed8e4b2 LA无盘启动关机 | LA无用户执行/ELF/PCI盘路径，不能计官方通过；known NX XFAIL保留 |
| 架构、文档、AI与来源 | design模块、debug-log、references、ai-usage、逐阶段证据/提交草案 | 文档持续维护；最终设计报告/视频/本届有效成绩仍未完成 |
| 用户保留Git/平台提交控制 | 暂存区为空；未commit/push/平台提交 | 不能自主发布；可审阅文件清单和正文已准备，实际Git/平台操作仍须范围授权 |

固定环境：镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，nightly-2025-05-20/QEMU10.0.2，8CPU/16GiB、smp1、非特权无网络容器；旧文档LA PCI/MMIO混用命令不直接照搬。

实际日志、脏源码归档和产物留在忽略logs与对应服务器run，不入Git。细节见[线程阶段](stages/2026-11-22-thread-exit.md)、[原盘](platform-image-audit.md)、[独立构建](delivery-build.md)。原盘接受证据不证明完整ABI；尚未达到后续省赛/区域赛有效成绩、最终文档/视频等要求。

候选验收新入口：`bash scripts/remote.sh candidate-check`；WSL进程不可用时用native同名任务和`-AssetRun run.adadeec1`复用已校验公开资产。它在过滤后的独立源树、空target中离线构建，再运行这份源码生成的默认内核与未改官方盘。4GiB raw仍存于本次原项目run的tests-artifacts，避免把磁盘打入日志包。新原盘仅记录观察，固定tag checker须随后单独判定；所有失败保留。

初轮run.2157cea8在独立双构建后因绝对路径重复拼接而失败，QEMU未执行。已修复路径规范化，新run继续同一验证范围，不能把首轮CLI失败误记内核失败或已执行。


结论（2026-11-22）：按上述去年技术规则，有限功能初步代码候选已准备就绪。证据逐项成立，未要求全basic/LTP通过，也未把这种有限准备状态等同完整比赛目标完成。最终独立候选归档、同产物双启动和checker细节见[候选阶段](stages/2026-11-22-candidate.md)。公开文件逐项审阅、暂存区为空，提交正文见[candidate-commit.md](candidate-commit.md)；未获授权，不执行Git或平台发布。
