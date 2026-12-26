# 初步候选的逻辑提交划分（2026-11-22 历史归档）

> [!NOTE]
> **历史提交归档**：本文档记录 2026-11-22 首个有限功能候选推送至比赛仓库时的 3 笔逻辑拆分提交方案。此后项目已陆续完成至 Phase 39 并确立 [Apache License 2.0](../LICENSE) 开源许可，最新交付状态见 [README](../README.md) 与 [操作系统设计与分析文档](final-design-report.md)。

2026-11-22用户明确授权：将本轮已验收候选按合适逻辑拆分commit并推送指定比赛仓库；身份/远程仅设本仓库，禁止全局设置。原“一次完整候选”建议由本次用户要求替代。保留已有5个真实commit，不重写、变基、倒填日期或伪造阶段历史。下列拆分是对已完成工作区的逻辑整理，不代表逐阶段开发或逐commit单独验证。

1. `build: vendor offline dependencies and preserve filtered source inputs`
   包含11包原源码/许可/原校验清单、精确隐藏备份与恢复工具、Cargo闭包和target配置、构建准备、恢复契约。显式保护vendor与备份原字节，不让Git文本转换破坏Cargo校验。验证为最终组合候选中的18项Linux契约、过滤树/空缓存双构建；此中间commit未另行独立运行。
2. `feat(kernel): execute isolated RISC-V programs from the test disk`
   包含已有分页/堆成果及受检用户空间、陷入/恢复、ELF/解释器/auxv、独立进程族、FD/只读FS/metadata、私有VM事务、熵、线程登记、配置组和真实执行预算；相关内核探针源码、设计/调试/AI/来源同行审阅。验证为234宿主、Clippy、user/nested/thread/process/resume/VM及最终原盘；不是该中间commit的独立测试记录。LA仅内核构建/启动。
3. `test(workflow): verify focused regressions and the submission candidate`
   包含聚焦构建/运行、失败重跑、原盘/版本checker、同产物独立交付验收、服务器证据运输、README与阶段/交付文档。对应run.ab4c57bf最终组合：独立过滤源/空缓存离线双ELF，原盘两组各19 passed/12 failed/1 fault，同产物RV/LA启动关机。未跑LTP/LA官方用户程序、无平台成绩。

每组commit正文写实际目的、范围、最终组合证据及中间验证限制，披露原MiniMax与Codex实际参与。相关原始日志、盘、二进制、缓存与私有env不入Git。逐组只暂存精确路径，检查暂存区与真实blob后提交，不使用git add .。最终Git对象文件与已验收源码另核对，不能用工作区结果直接冒充未核对的提交版本。

授权范围是本轮候选及发布所需的配置/文档核对，不延伸到后续新功能。后续实现仍按阶段推进。项目自己的开源许可尚由开发者决定；11包保留其原始许可。首次技术门槛见[验收表](submission-readiness.md)，完整比赛能力/材料/有效成绩仍未完成。
