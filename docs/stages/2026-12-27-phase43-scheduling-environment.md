# Phase 43 · 单核线程调度与进程环境对照

## 目标和约束

用户要求按组委会通知自查、争取 2810 且无回退。沿用 [Phase 40](2026-12-26-phase40-timer-and-prefault.md) 未提交的暂存区，HEAD 为 f163a2d，内核源码摘要 94d0c96962224b046430a48754dc345fb1a067d3260cd7dd7a6e9e1cc2586f23。未插桩交叉实验 cross-base 与其一致。历史功能分 2094 加默认完整盘六套件离线 700.02730，缺口为 15.97270。按每项 2 分计算，四列两项 malloc_thread 和四项 pthread 算到满分也仅能增加 12.01328，单独优化线程项无法达到目标。

所有实验在独立副本运行，保持用户指令、返回现场、硬件时钟、测试盘和库绑定不变。调度变体仅改变既有调度决策的参数。配置试验在 user_elf.rs 初始命令的环境列表统一加入同一项，无程序名、路径、架构、测试组条件，后续 execve 沿用调用方环境。测试统一环境的效果不构成在内核中设置这些默认值的合规许可。尤其不能因某个套件回退而为它添加例外。正式代码继续沿用 Phase 40，不恢复历史的目录注入。

## 调度试验

远端 p40.ki2XI2tf 下目录均带 p43- 前缀。修改 kernel/src/process.rs 的 slice_quantum、线程创建顺序、CALL_QUANTUM_CONTENDED 或 futex_handoff_limit。未改计时源、时间换算和测试预算。基线调度时间片 10 ms。下表使用同计划首轮相对 base 的四列 libcbench 变化。

| 后缀 | 策略 | 差值 |
|---|---|---:|
| hz1000 | 1 ms | −0.050341 |
| hz250 | 4 ms | −0.016337 |
| hz50 | 20 ms | +0.004928 |
| hz25 | 40 ms | +0.007313 |
| parent | 直接创建线程时父线程优先 | −0.017350 |
| child | 直接创建线程时子线程优先 | −0.103779 |
| budget128 | 多于八个就绪线程时调用配额从 16 改为 128 | +0.000511 |
| hand64 | futex 直接切换等操作连续上限从 1024 改为 64 | −0.008163 |

复测 hz25 的三轮中位数仅高 0.006922，用户指令中位数反而增加 2306248。较长时间片可能推迟其他就绪线程获得处理器，未验证最坏响应时间，不采用。

额外用 p43diag/diag.c 和 p43diag/run 统计部分用户原子操作和内核快路径入口。按反汇编助记符匹配 AMO、AMSWAP、AMADD、AMAND 和 SC 等，计数不能解释为锁竞争失败次数。try_in_trap_futex_switch 仅统计函数入口，不等于阻塞或成功切换。in_trap_spawn_thread_commit 也未覆盖内联、普通调度等路径，不能当作线程创建总数。musl-rv 的 pthread_createjoin_serial2 在 child 下 futex 快路径入口从 55 增至 5000，musl-la 从 168 增至 4996。parent 下 glibc-rv 的 pthread_createjoin_serial1 从 6 增至 2500。uselesslock 在这些变体中每列仍有约 200 万次所统计的原子操作，futex 快路径入口各 1 次，调整调度不能直接消除这批用户态工作。

## 统一环境试验

依据 [glibc 内存分配文档](https://sourceware.org/glibc/manual/latest/html_node/Memory-Allocation-Tunables.html) 和 [线程文档](https://sourceware.org/glibc/manual/latest/html_node/POSIX-Thread-Tunables.html) 选择 GLIBC_TUNABLES。盘上两个 glibc 静态程序的可识别选项有差别，不能假定每个参数在两端都生效。mutex_spin_count 仅作用于自适应锁。下表为首轮相对 148.734711 的变化。

| 后缀 | 参数，省略 glibc.malloc 或 glibc.pthread 前缀 | 差值 |
|---|---|---:|
| envspin | mutex_spin_count=0 | −0.000321 |
| envarena | arena_max=1 | +0.052132 |
| envcache | tcache_count=64 | +0.066284 |
| envlarge | tcache_count=1024 | +0.098599 |
| envnone | tcache_count=0 | −0.696774 |
| envfast | mxfast=0 | −0.403809 |
| envstack | stack_cache_size=67108864 | +0.000863 |
| envpad | top_pad=262144 | +0.026161 |
| envmix | arena_max=1，tcache_count=64，mutex_spin_count=0 | +0.115212 |
| envmedium | arena_max=1，tcache_count=256 | +0.123705 |
| envsingle | arena_max=1，tcache_count=1024 | +0.147225 |
| envdeep | arena_max=1，tcache_count=4096 | +0.180059 |
| envnofast | envdeep 再加 mxfast=0 | +0.211209 |
| envcombo | envsingle 再加 top_pad=262144 | +0.174804 |

三轮中位数 base 148.734531，envnofast 148.944648，相差 0.210116。用户指令中位数少 5460545，内核指令多 928115。收益主要来自 glibc 小块分配、线程分配和正则编译。首轮 glibc 的 malloc_thread_stress 报告 res 在 LA64 从 1440 增到 1484，RV64 从 868 增到 916。虚拟地址范围缩小不能直接解释为驻留内存降低。禁用 tcache 则使两端 glibc 的 malloc_thread_local 所统计原子操作从约 61 万增加到约 103 万。

## 关闭插件后的交叉验证

独立执行原盘 libcbench 和 lmbench_all lat_proc 的 fork、exec、shell 操作，参数为 -P 1，先 musl 后 glibc。按各自三轮中位数与相同启动计划的基线 148.732981 比较。下列百分比为 fork+/bin/sh -c 延迟的相对变化，正值表示变慢。

| cross- 后缀 | libcbench 差值 | glibc-la | glibc-rv | musl-la | musl-rv |
|---|---:|---:|---:|---:|---:|
| hz25 | +0.007417 | 0.00% | 0.00% | 0.00% | −0.02% |
| envmix | +0.115332 | +4.88% | +9.14% | +7.32% | +10.54% |
| envcombo | +0.175965 | +5.93% | +10.74% | +7.11% | +10.30% |
| envdeep | +0.181818 | +3.53% | +6.75% | +5.35% | +7.98% |
| envnofast | +0.210442 | +4.42% | +8.37% | +6.73% | +9.80% |
| neutral | −0.000778 | +3.50% | +6.98% | +6.74% | +9.80% |
| short | +0.051869 | +1.07% | +1.98% | +1.91% | +2.83% |

neutral 把 envnofast 的变量名换成等长的 UNUSED_CONTROL，保留值。即便分配器不使用该参数，额外的环境项也能复现大部分启动开销，不能把全部回退归因于分配器。short 仅用 MALLOC_ARENA_MAX=1，仍有延迟代价。以公开公式复算 envnofast 的 12 项进程延迟，合计只少约 0.00142 分，但实际延迟回退确实存在。envcombo 还让 glibc-rv 的 fork+exit 和 fork+execve 分别变慢 4.11% 和 2.78%。

## 复现与结论

沿用 [Phase 41](2026-12-27-phase41-score-budget.md) 的官方 Docker 镜像、nightly-2025-05-20、只读盘、QEMU 10.0.2、单核 1 GiB、icount shift=1,align=off,sleep=off 和 rtc base=utc,clock=vm。各目录有独立源码和脚本。插桩版运行 bash go，复测 bash repeat，诊断版运行 bash ../p43diag/run。无插件交叉版在隔离副本运行 bash go quick 和 bash repeat，前者调用 out/cross.sh 生成短测计划。禁止在主工作树直接运行。日志位于各目录 out、repeat2、repeat3 或 diag。首轮拉取交叉日志时误用单轮目录路径，改为按三个子目录提取并重新校验。

本机临时目录 phase40-check.fBffTTQh 下使用 score.py 调用公开判分脚本，compare43.py 和 median43.py 比较插桩数据，diag43.py 核对诊断事件，cross43.py 核对无插件结果。41 轮插桩、8 轮额外诊断、24 轮无插件交叉共 73 轮双端运行。插桩复算逐轮核对四列各 27 个正耗时及名称，时间换算偏差低于 0.9%。交叉测试逐轮检查两端正常退出、各两组 PROCBEGIN/PROCEND 和六条进程延迟。未对任何候选执行完整盘或线上送测。

现有收益远低于缺口，无法满足 2810 及无回退要求。未采纳候选。后续若研究启动成本，可先剖析真实 execve 的字符串复制和初始栈构造，保留调用者传入的全部参数、环境及错误语义。
