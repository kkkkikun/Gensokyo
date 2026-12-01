# 2026-11-29 官网评测复盘与下一阶段计划

## 基线与计分

用户提供的官网成绩为 **1852.4730241862144**，上次为 **448.410007155637**，提高 **1404.063** 分。四列的原始分合计 **4408.110**。LTP 的 **2920** 是子项原始分，折算后为 **364.363** 分。

用本地保存的评测器 `oscomp/autotest-for-oskernel@d1bb3a3c4b27274e196a2648518525c1a304e339` 作离线对账。其 `kernel/postwork.py` 对 `ltp-glibc`、`ltp-musl` 分别合并 RV64 和 LA64 后，按 `500 × log10(1 + 9 × min(raw, 10000) / 10000)` 折算，其他项直接相加。代入本轮 glibc 1462、musl 1458 和上轮各 226，两轮总分都精确吻合。若其他分数相同，从本轮起每列多 100 个 LTP `Summary: passed`，模拟总分约加 **32.53**。此估算基于历史评测代码和两轮观测，当前部署版本仍待平台确认。[历史评测器](https://github.com/oscomp/autotest-for-oskernel/blob/d1bb3a3c4b27274e196a2648518525c1a304e339/kernel/postwork.py)

| 核查项 | 观察 |
| --- | --- |
| LTP | 四组各 **164/164 ELF** 退出 0，`unsupported=0`，`failed=broken=warnings=0`。名单和顺序与两份仓库启动计划一致。历史判分器复算 glibc **731**、musl **729**，双架构一致。每组另有两条旧格式 `TPASS` 未计入。 |
| Basic | 四组均 **92**。与截图匹配的历史 judge 对每组计 **92/102**，仅 `mount`、`umount` 各 0/5，合计有条件的 **40 分**空间。前一阶段的 92/97 使用另一份离线 checker。四组串口均出现 `mount return: -2`。 |
| 串口 | 两份官网导出均在约 1 MiB 截断。每架构两组 LTP 约 **866 KB**，其中 `Gensokyo:` 诊断约 **640 KB**。RV64 截到 `busybox-glibc` 中途，LA64 截到 `lua-musl` 结束后。后续基准已有得分。历史评测器先读取原始串口判分，导出时才截断，现有文件无法用于核对末尾关机和资源回收。 |
| cyclictest | 官网 LA64 musl 为 **0**，其余三组约 **5.26–6.27**。较早的原盘 `run.7A2g7TIj` 中 LA64 musl 四阶段均报 `unable to get scheduler parameters`，已有 syscall 审计未见 120/121。该轮 LA64 glibc 压测 P8 虽打印成功，8 线程中有 7 个 `C=0`。较早的 RV64 `run.gd7PKGj1` 两套 libc 也有这一现象。 |
| 计分覆盖 | 官网表未列 UnixBench，glibc 两列 `libctest` 为 `-`。历史仓库没有单独的 UnixBench judge，但有 glibc libctest judge。本轮部署的启用项仍待确认。保留两者的原盘兼容验证，核实计分后再决定新增投入。 |

本地比较点为 `95112513fa8dea94e5847bcdfda70b708ff6cf5d`，其相对代码提交 `8df1995` 仅有文档改动。当前证据能核对 LTP 启动配置，官网作业 ID、实际提交 SHA、产物和原盘哈希仍需从作业详情关联。日志命令均为 `-m 1G -smp 1 -rtc base=utc`，RV64 单块 VirtIO MMIO、LA64 单块 VirtIO PCI。官网 QEMU 版本及墙钟退出状态未从导出确认。同批本地证据使用 Python 3 切分完整分组，直接以 stdin 调用上述历史 `kernel/judge/judge_basic-*.py` 和 `judge_ltp-*.py`，并读取较早服务器串口作对照。本轮未重跑 QEMU 或官网。

| 官网导出（原始文件保持在 Git 外） | SHA-256 | LTP 行号区间 |
| --- | --- | --- |
| `logs/officer/LoongArch输出 (3).txt` | `5ec8dcc2645482686975cedcdacd1ea6a9fae5fbdba71a706e0b92574bde7452` | musl 1827–8573，glibc 8575–15321 |
| `logs/officer/Riscv输出 (3).txt` | `bd566a8bb335d2b02a275d3acaf197fe45dce3e92392791548a8cabcb160dce2` | musl 1901–8647，glibc 8649–15395 |

离线对照入口见 [Phase 0 官网基线](2026-11-26-official-eval.md)、[Phase 4b 默认套件和远端日志](2026-11-28-phase4b-default-cyclictest-lmbench.md) 与 [Phase 4c LTP 筛选](2026-11-29-phase4c-ltp-164-expansion.md)。

## 执行顺序

1. **先冻结可复现基线。** 以当前代码和原盘先完成双架构完整默认入口，使用固定镜像、同一份源码、单核 1 GiB，保存完整串口、配置、耗时及哈希。现有入口为 `scripts/default-entry-check.sh` 与 `scripts/check-default-entry.py`。先争取取得官网完整原始串口。若平台只提供截断版，再在 `disk_suite.rs` 将成功路径重复诊断收敛为简短摘要，保留完整诊断开关、失败/超时和资源告警，以及原盘程序输出、分组和判分标记。若输出调整影响测试耗时，同一快照对比开关两侧的功能结果和计时。验收包括两架构各 24 组边界、既有失败明确标注、关机与资源回收、LTP 小计一致。旧跑次的 3600 秒是本地/历史评测器预算参考，官网实际超时仍需确认。
2. **短查 Basic 挂载，主线扩 LTP。** Basic 先确认平台是否支持接入辅助盘，以及该布局能否为原测例提供真正的 `/dev/vda2`。仓库已有真实 MBR/FAT32 夹具和只读 VFS 实现，现有设备名依赖第一块盘的分区槽，历史 runner 即使支持第二块盘也需另验设备枚举与名字映射。对照原盘单盘、真实 FAT32 夹具和平台认可的布局；若缺可用挂载源，记录结果并转回 LTP。离线门槛为四组原测例由历史 judge 核对至 **102/102**，实际增分由下一轮官网结果确认。LTP 复用 297 例筛选记录，先测已实现的信号、定时等待和文件 I/O 调用族，候选按四组 `Summary: passed` 增量、运行时和缺失语义排序。先追求每列约 **+100** 的一批，按四组原 ELF 零失败、资源平衡、整盘时长余量纳入 `config/boot-plan*.conf`。日志中的 CPU 时钟 `TCONF` 可纳入定向候选，架构缺失的旧 `select` 编号和 libc 主动跳过项可留在现有边界。
3. **验证 cyclictest 运行语义，再做性能优化。** 用 `scripts/cyclictest-probe.sh` 复现 LA64 musl 原 ELF，对照原二进制反汇编、系统调用轨迹和同架构 Linux。若在 Linux 也于发起对应 syscall 前失败，交由组委会确认原盘程序；若能定位内核差异，只修对应语义。其余三组将 P8 的活跃采样线程数、样本数与 hackbench 生存期作为调度诊断。性能第一轮用 `lmbench` 的 fork/exec、文件/块读和 IPC 延迟做三次同配置 A/B，同时记录 P8 采样与 `lmbench` 校准回退次数。按实测热点决定是先做 ELF/块读、调度热路径还是页表/COW，限制单次变更影响范围。
4. **每个候选带上可用的交付证据。** 记录源版本、镜像和产物哈希、命令、异常、双架构差异以及原始日志位置。至少保存一次完整默认入口和一次可回溯的官网成绩，同时整理设计文档、构建说明、AI 使用和演示材料。下一次官网优先选能独立对账的候选，比较 LTP 折算收益、Basic 断言、各基准组分和完整运行时长。首轮只安排完整基线、挂载与 cyclictest 的定向排查，以及一小批 LTP 候选。性能重构放在确立瓶颈之后。

验收始终复用原盘脚本和 ELF，沿用真实 syscall、VFS 和计时语义。阶段计划为未提交文档，现有内核和启动计划未改。

计划第一步的实跑证据见 [服务器双架构默认入口基线](2026-11-29-dual-default-baseline.md)。
