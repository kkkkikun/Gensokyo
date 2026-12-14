# Phase 25 · lmbench 路径查找、描述符就绪和管道唤醒

## 目标与基线

最近一次能关联版本的官网成绩为 Phase 18 的 198.67，四列依次为 48.37、50.33、50.12、49.86。此前榜首合计 249.61，其中 glibc-la 和 musl-la 的差距约 15.30 和 13.68。250 是官网冲刺目标。上轮未提交信号修正已经影响 lat_sig，不能再用 7789382 代表本阶段实验起点。

对照版本取 Phase 24 完整验证的 run.ASmoQCII，源码归档 SHA-256 为 `f78332b926c9806ae9a33eb3ec85922b578cd33292dc576a6ea88e2250668ea3`。本次在 scripts/remote.sh 的 perf-ab 基线位置增加 snapshot:run.XXXXXXXX，先按本地运行记录校验远端归档，再解包进隔离容器的基线目录。保留原有 commit 入口。不提交临时基线。

基线剖析 run.vDeboUJa 的 RV64 musl 文件事件约 72.7 万次，其中慢 read 约 42.5 万次。LA64 musl 文件事件约 98.6 万次。两侧 pselect6 的平均内核计时分别约 12.0 和 7.4 µs。剖析会改变开销，以下对照只用 contest 构建。

## 两组候选与约束

1. 第一组包含文件名解析和进程身份管理。kernel/src/file.rs 在 FastFileGuard 生命周期内只保留一个普通文件的正向解析结果，核对重新从用户态读入的完整路径和末级符号链接跟随方式。长于 128 字节的名字照常解析。命中后仍取实时元数据，沿用打开标志、挂载和访问检查，独立分配打开描述。任何可能修改目录、挂载、凭证的慢调用或切换前先销毁缓存。kernel/src/task/mod.rs 预留完整容量，仅遍历到最后一个有身份的进程，重用内部空洞，僵尸回收前不复用身份。子进程退出通知也只扫描活跃范围。
2. 第二组在第一组之上优化宽 pselect6 和管道重试。宽集合只记录由普通文件或固定就绪设备分支确认的位，分开统计读写，异常集不继承就绪。套接字、管道和事件对象每次重新查询。可能更换 fd 的快速调用和 guard 退出都会清空位图。阻塞 read 重试重新核对描述符和保存的用户栈指针，复用原 pipe_io 的复制后消费顺序，仍阻塞或不是管道时回到原调度逻辑。
3. 双架构使用相同 Rust 路径，限定单核、内核关中断和不可重入的用户执行片段。不更改 syscall ABI、汇编、原盘或计时器。新增陷阱内可变命名空间操作时，必须同步失效正向解析结果；增加分配或替换 fd 的快速系统调用时，必须同步失效就绪位图。

## 复现

固定 pre-20250615 双架构盘 run.FXpNzNAV，项目固定 os-contest 容器，nightly-2025-05-20、QEMU 10.0.2、1 GiB、单核。每个架构内部按 ABBA 交错，宿主机同时有其他负载。原始日志在 logs/remote/各运行编号/，不入 Git。

```bash
bash scripts/remote.sh perf-profile run.FXpNzNAV lmbench dual
for arch in rv la; do
    bash scripts/remote.sh perf-ab run.FXpNzNAV snapshot:run.ASmoQCII lmbench "$arch" 2
    bash scripts/remote.sh perf-ab run.FXpNzNAV snapshot:run.ASmoQCII libcbench,cyclictest,iozone,iperf,netperf "$arch" 2
done
bash scripts/remote.sh readv-check
bash scripts/remote.sh pthread-check
bash scripts/remote.sh default-entry-check run.FXpNzNAV
```

两组均为未提交工作树，git diff -- kernel/src 的 SHA-256 前缀分别为 89c2e91ad89b 和 f418e62d261f。核对变更时需区分此前未提交的 Phase 19–24。第一组 RV/LA 对应 run.b7YV7OJl、run.5J2sBHxE，第二组对应 run.HNPfaNQu、run.6EXKJoAk。其他五套件对应 run.KiVhXpcg、run.7ZkYp81d。

本地格式检查、359 项宿主单测、两架构默认及 contest Clippy 拒绝警告均通过，见 logs/p25.VRaRub6J/check2.log。新增身份表空洞复用、尾部收缩和父进程退出收养测试。第二组内核构建后更新自有 tests/user/fd.c，run.wfXeyC2p 和 run.rgU2mfwF 验证了同址改名、修改后重读大小、unlink 后旧句柄、70 号描述符读写重复计数和关闭后 EBADF、管道故障及 EOF、线程、信号、等待与回收。两次专项任务和日志取回均成功。

## 双轮结果和证据边界

第二组和全量任务 run.ONYwilzU 的源码归档 SHA-256 为 `89862ad48128158678f923a0ba54be41fa64716353eacf449b921034fab51d16`。更新测试后，探针及其他五套件的归档为 `5712d13621ad824367d1fb3f886d9193f569fcc9050fc0f97ae1de913c3ebaf4`，内核差异摘要未变。两组对照均按各自基线取中位数，未拼接最快轮次。

| 候选 | glibc-la | glibc-rv | musl-la | musl-rv |
|---|---:|---:|---:|---:|
| 路径及身份表 | +7.3% | +15.1% | +9.8% | +13.0% |
| 再加宽集合就绪及管道重试 | +22.5% | +30.0% | +22.3% | +25.9% |

第二组各项为微秒，左边是同次实验 Phase 24 对照，右边是候选。

| 子项 | glibc-la | glibc-rv | musl-la | musl-rv |
|---|---:|---:|---:|---:|
| stat | 9.68 → 3.99 | 14.76 → 5.22 | 9.69 → 3.93 | 14.90 → 5.31 |
| open/close | 9.87 → 4.16 | 16.69 → 6.98 | 12.60 → 4.30 | 16.60 → 7.00 |
| select 100 fd | 9.62 → 1.67 | 13.88 → 2.57 | 9.82 → 1.87 | 13.95 → 2.79 |
| pipe latency | 52.33 → 48.25 | 86.63 → 80.88 | 53.08 → 49.24 | 88.11 → 81.09 |
| fork + exit | 5035 → 4878 | 762.57 → 646.88 | 1660.29 → 1592.18 | 602.50 → 485.71 |

RV64 对照退出 0。LA64 两侧 glibc 的 Pagefaults 为负，各只有 24/25 项正值，脚本返回 1。四列合并复核如下，预期返回 2 并标明缺项。可比项几何平均 1.2513 倍。该统计不涵盖原盘所有无标签的输出，且官网每项权重、封顶与归一化未核实，不可用 198.67 乘这个比值预测分数。

```bash
python3 -B scripts/perf-score.py --suites lmbench \
  --base logs/remote/run.{6EXKJoAk,HNPfaNQu}/logs/perf-ab/base \
  --cand logs/remote/run.{6EXKJoAk,HNPfaNQu}/logs/perf-ab/cand \
  --expect-rounds 2 --expect-archs riscv64 loongarch64 \
  --json-out logs/p25.VRaRub6J/final.json --md-out logs/p25.VRaRub6J/final.md
```

追加 run.dpELXn4N 在 LA64 上重跑 ABBA，整体约 +25.0%。glibc-la 的 Pagefaults 各仅一个正样本，覆盖门禁仍未通过。首次 glibc-la 文件写带宽下降 21.3%，复测方向反转，两次各出现一次约 62–65 万 KB/s 的低值，不能归因到代码。LA64 两列 Protection fault 的中位数均持续变慢（首次约 4.39 → 5.21、4.51 → 5.34 µs），应单独复核信号基准扣减和 guard 进出成本。未通过降低时钟精度、修改原盘或增加人为延迟来改变指标。第一组和第二组都以同一历史快照为对照，没有对每个内部改动独立做因果归因。

## 其他套件和全量状态

其他五套件的独立 ABBA 已结束。合并报告 logs/p25.VRaRub6J/guard.md 中 iozone +1.2%、libcbench +0.5%、iperf +2.0%、netperf 约持平。cyclictest 的 STRESS_P8 在基线三列和候选 musl-rv 有未采样线程，两个任务均返回 1，合并检查返回 2。样本不等，不能把延迟均值变化当作确定收益。宿主 Python 回归 36 项通过。

run.ONYwilzU 全量回归（日志目录 `logs/default-entry.TlaBc6ET`，源码归档 `89862ad48128158678f923a0ba54be41fa64716353eacf449b921034fab51d16`，`kernel-rv` `399f1c50f367...`、`kernel-la` `b820e8bb35a1...`）已结束并完整取回（`Status: 0`、`Task status: 0`、`Evidence fetch status: 0`）：

| 架构 | 用时 | 24 组检查器 | LTP musl / glibc 通过 | LTP 跳过 | libctest musl / glibc | 回收与原盘 |
|---|---:|---|---:|---:|---:|---|
| RV64 | 1709 s | `DEFAULT ENTRY PASS` (24/24) | 4993 / 5055 | 105 / 107 | 217 / 177 | 堆帧平衡，原盘 `95973543...` 不变 |
| LA64 | 1675 s | `DEFAULT ENTRY PASS` (24/24) | 5018 / 5105 | 92 / 80 | 217 / 179 | 堆帧平衡，原盘 `1aa79d03...` 不变 |

四列 LTP 合计 20,171 passed / 0 failed / 0 broken，0 PANIC，0 未支持系统调用。LA64 `lmbench-glibc` 的 `Pagefaults` 仍为负值（`-0.1127 µs`），与 Phase 24 一致。未提交、未送官网，不声称已达 250。
