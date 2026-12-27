# Phase 44 · exec 参数、堆页清零与空目录回收

## 目标和基线

[Phase 41](2026-12-27-phase41-score-budget.md) 的 2802.57 假设多个内核开销归零和大量指标同时满分。用户本轮要求至少 2802，仍须按实际数据验收。假定功能 2094，需要离线六项合计 708，较 [Phase 40](2026-12-26-phase40-timer-and-prefault.md) 的 700.02730 还差 7.97270。未修改用户程序、计时、启动环境、测试盘或正式计划。暂存区保留 Phase 40，未提交，HEAD 为 f163a2d。机器间以 kernel/src 内容摘要匹配。

## 实现与边界

1. [exec.rs](../../kernel/src/exec.rs) 的 Memory::single_page_string 在旧地址空间冻结时借用一段已验证可读的页内 RAM。最大长度受页尾和剩余上限同时约束，遇 NUL 仅复制前缀到独占 Vec，无用户引用逃逸。跨页、文件共享页或无法直接翻译时仍走旧的逐字节读取，保持路径、参数和环境的上限及 EFAULT 行为。Vec 申请失败传回 ENOMEM。路径、argv、env 和脚本重写共用已有捕获逻辑。
2. **已撤回的候选** [user_elf.rs](../../kernel/src/user_elf.rs) 的 build_stack 对独占未激活的根调用 map_anonymous_private，整个 64 KiB 区间仍占用 16 页启动预算，禁止替换已有映射。普通配置由匿名 VMA 保留地址，内核复制启动块和用户首次访问时分配清零页。fork 保留未触及区间，已写页使用原有 COW。缺页可能推迟实际分配失败，驻留统计随触页变化。宿主测试和 user-probe 配置存在主动分配路径，因此需要在 contest 配置额外运行真实 ELF。
3. 最终保留原先的 16 页立即映射。将 [Phase 41](2026-12-27-phase41-score-budget.md) 验证的连续清零用于 [user.rs](../../kernel/src/mm/user.rs) 的 resolve_heap_batch。每次遇到物理地址不连续，立即清零上一段。批分配只成功一部分时同样清零最后一段。清零时每个帧都有独占句柄且尚未写入用户 PTE。未扩大预取窗口，保留缺帧、映射失败的释放逻辑及 user-probe 原分配路径。
4. [ramfs.rs](../../kernel/src/fs/ramfs.rs) 的 remove_at_slot 先取出条目，再减少 live_count。仅当最后一项移走时，clear_empty 可跳过所有 None 槽的析构扫描。调试构建断言槽全部为空。所有权已随取出的 Entry 离开目录，散列表清零、复用提示、时间戳、配额和打开句柄生命周期不变。散列表清零本身仍随容量增长。

两端执行相同 Rust 逻辑。新 [栈探针](../../tests/user/exec-stack.c) 分别用 RV64 的 ecall 和 LA64 的 syscall 0，进入 C 之前按各自 ABI 传入初始 SP，核实堆收缩再扩展、对齐、低端清零、fork 前写入和 fork 后首次写入的隔离、跨页参数及环境终止。入口为 `bash scripts/exec-stack-probe.sh`，自行生成小型 ext4 测试盘，只读运行。另增页末 NUL、越界缺页、跨页参数与同址环境捕获测试，以及多轮交错删除与节点限额复用测试。

## 对照与复现

远端 p40.ki2XI2tf 下，沿用 Phase 40 的官方容器、发布盘摘要、nightly-2025-05-20 和 QEMU 10.0.2 单核 1 GiB，性能和完整盘用 icount shift=1,align=off,sleep=off 及 rtc base=utc,clock=vm。短测仅在隔离副本用 bash go quick 调用 out/cross.sh，运行原盘 lat_proc 的 fork、exec、shell 和 lat_fs。以 musl、glibc 顺序在两个架构执行，复测用 bash repeat。不可把短测当完整盘成绩。

- 首次 p44-base 生成命令因 sed 分隔符转义失败，改为 p44-control。p44-clear 文本替换未命中，p44-mix1024 和 mix64 同样未启用空目录优化。核对源码后改用 p44-fast 和 p44-both1024。三项联合为 p44-combo。
- 降低 fork 只读段预映射阈值的 p44-ro64、ro256 相对 control 首轮进程三项四列合计分别下降约 0.162、0.090，放弃。叠加三项优化后的 both64、both256 也未挽回，保留已有阈值。
- 历史限制复核。原盘 hello 为无 shebang 的脚本文本，指向缺失的 /code/lmbench_src/bin/build/lmbench_all。对照日志仍有 not found、Exec format error。详见 [早期记录](2026-11-27-phase3l-server-validation.md)。lat_proc 的 shell 输出只能比较原盘该路径的开销，不能证明内部 hello 执行成功。[Phase 43](2026-12-27-phase43-scheduling-environment.md) 的 shell 对照也受此限制。没有改写脚本、绑定临时替身或屏蔽错误。

## 取舍与实测

进程和文件系统 11 项四列合计，三轮取总分中位数。相对 control，单独 exec +0.021401、空目录 +0.021338、按需栈 +0.011668。三者联合 +0.051717，四列中位数均有改善。各自取中位数后不能直接相加。

按需栈候选源码摘要 2e6a5be4…5f6eeed，完整盘 full44 两端均通过，六项 700.07155。独立六套件 perf44 为 700.08198。进一步用 p44-lc 前缀的目录执行 libcbench 三轮。base、orig、old 分别为对照、三者联合、撤掉按需栈，四列中位总分分别为 148.73357、148.75317、148.73428。orig 的 malloc_big1/2 两项四列中位数分数分别下降约 0.00351 和 0.00374，另有三项线程指标下降约 0.00116 至 0.00247。栈顶预映射 1、2、4、8 页都没消除这一现象。首次混合映射脚本未转换 PAGE_SIZE 的 u64 类型，修正为 usize 后重测。old 的上述下降缩小到 0.00005 以内。额外匿名 VMA 可能增加查找或维护成本，未直接定位到具体指令。恢复原栈并加入堆页连续清零的 heapold 测得 148.74824，作为最后一轮组合。保留原始栈分配失败时机和驻留语义。

| 六项公开脚本原始分 | 完整基线 fullfix | 最终 full44c |
|---|---:|---:|
| lmbench | 272.84627 | 272.86440 |
| libcbench | 148.72637 | 148.73648 |
| iozone | 159.32396 | 159.32398 |
| cyclictest | 31.98161 | 31.98162 |
| netperf | 39.53983 | 39.54008 |
| iperf | 47.60926 | 47.60948 |
| 合计 | 700.02730 | 700.05603 |

独立性能计划 perffix → perf44c 为 700.02205 → 700.06302，其中 netperf 39.54097 → 39.53910、iperf 47.60987 → 47.60985。完整盘 fork+execve 四列延迟下降 0.61% 至 3.98%。单项仍有下降，最大为 RV64 musl 的 10k create，从 224109 降至 196486，约损失 0.00735 分，独立计划中则从 197763 升到 212116。不能保证逐项无回退或将小幅变化全部归因于代码。按历史功能 2094 估计约 2794.05603，仍差 7.94397。即便基线的进程三项与文件系统八项全部按 2 分计算，增量也只有 3.13244。未送评，无新增官网成绩。

## 验证证据

- 最终未提交内核源码树按仓库根目录执行 `find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum`，本机和远端均为 `ae99d4f34177420d5670bbedd4cc4340fc05bf1c607f083275fe1834136af31d`。暂存区差异 SHA-256 保持 1bddd9e5…1be476d。
- 本机 /tmp/gens44/check44c 记录 cargo fmt --all -- --check、cargo test --lib --config config/cargo.toml --offline --locked（390/390）、python3 -B -m unittest discover -s tests/regression（36/36）、双架构默认、contest 与 disk-suite 共六组 clippy -D warnings，以及工作区和暂存区 diff --check。
- 远端各目录执行 bash ../launch，参数分别为 full44c 的 all、perf44c 的 perf、probe44c 的 probe 和 timer44c 的 timer。日志见对应 out/status 与 out/*.serial.log、timer44c/logs/la-itimer.1NP0m8z8。完整盘 2105 秒，两端各 24/24 组、1672 次 ELF 执行，默认检查器核验原盘哈希和资源回收。对照摘要只出现串口摘要、时钟读数及性能测量字段变化。双端真实定时器探针通过。
- 本机临时目录 phase40-check.fBffTTQh 内 score.py 和 functional.py 对两端日志分组调用公开 judge，分别传入 fullfix 和 full44c。basic、busybox、lua、libctest、LTP 四列原始合计依次为 368、216、36、790、20487，20 份结果合并 JSON 逐字节相同。基线已有的子进程错误并未因此消失，不能推断所有程序均成功退出。
- probe44 与 probe44c 都在跑完 27 项并完成 make all 后因缺少跨任务的 default-kernels.sha256 中止。前者补齐输入后在 clean44 重跑成功。后者复制 full44c 清单并重跑脚本末尾校验段，另以 cmp 逐字节确认一致，记录在 probe44c/out/recheck。RV64、LA64 内核 SHA-256 分别为 4f88d00fd8d034a9aceeab8632784fa97e3b306e17200ccf2b260a2670166489、572755fd7a3ad7a71d35c22d25b5e8fada88745cee41f392fef6c13648628e7d。ABI 探针堆峰值 1131824、1395216 字节与基线相同。
- 最终双端专项探针日志在 heap44c/logs/exec-stack.pPvt1gp7。83 页堆逐字节检查零值、写入 0xa5、收缩回起点，再重复一次。两端均通过，另验证 fork 隔离、12305 字节跨页参数、环境、资源回收和只读测试盘。链接器报告独立测试 ELF 存在 RWX 段，不能借此验证 W^X。此探针未控制物理碎片分布或强制部分分配失败。
- p44-final 复用 control 的短测计划，三轮双端均返回 0。用本机临时目录 measure44.py 按公开公式换算，median44.py 的目录列表增加 final。11 项总分中位数较 control +0.045167，进程 +0.012267，文件系统 +0.032900，四列中位数分别 +0.010329、+0.011383、+0.009168、+0.010526。RV64 musl 的 10k create 三轮分数中位数从 1.94478 到 1.94401，最大单次损失未稳定重现，仍需跟踪该项在完整计划内的波动。
