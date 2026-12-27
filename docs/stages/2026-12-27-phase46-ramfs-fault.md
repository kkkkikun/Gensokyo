# Phase 46 · RAMFS 私有节点回收与缺页查找

最终工作区采用[第二版](#第二版实现与复核)，仅保留 RAMFS 节点回收及堆页直接索引。完整盘折算约 2794.182。第一版因可重复的唤醒延迟上升被淘汰。

## 目标和取舍

[Phase 45](2026-12-27-phase45-ouroos-perf.md) 观察到对照内核文件创建删除和前六项分配合计领先约 2.74 分。这是整套实现的差距，不能视为本轮的预期增益。以 Phase 44 的 full44c 和 perf44c 分别作基线。功能按用户给定的满分口径折算 2094，完整盘起点约 2794.056，到 2802 需约 7.944 分。

在远端 prof46 运行短计划，以 QEMU 插件按翻译块累计、按 nm 地址近似归属。RV64 / LA64 的陷入入口约 650 / 590 百万条，express_openat 约 319 / 333 百万条，express_unlink 约 179 / 171 百万条。符号包含内联工作，不能直接换算成耗时或分数。

## 第一版实现和约束（已撤回部分内存改动）

- [ramfs.rs](../../kernel/src/fs/ramfs.rs) 的 express_unlink_file_hit_tail 仍在每次真实系统调用中核对目录项、完整短名及终止符。普通文件无映射、仅目录持有强引用、无弱引用且满足缓存与后备页约束时，移除后省去写私有节点的链接数和 ctime。父目录时间戳、配额、数据长度和目录可见性仍立即更新。缓存重新发布前各分配入口重置 inode、链接数和时间。打开句柄、硬链接或共享页不能靠这条路径提前回收。测试覆盖非对齐路径、持有句柄时回退以及复用后的身份和属性。
- [user.rs](../../kernel/src/mm/user.rs) 的 UserHeap::fault_index 先按页偏移取候选，再核对虚址，堆打洞后可退回二分。需求缺页和写时复制利用堆与其他映射记录不重叠的约束，先查堆。resolve_heap_fault 保留权限、锁页、清零和失败处理。 [user_store.rs](../../kernel/src/mm/user_store.rs) 的 PageChunk 先比较尾页，尾部命中和追加不再二分。
- install_fault_page 仅在成功映射且返回的末级表确为当前页表存储末项时，缓存 2 MiB 区间号和表索引。超出可表示范围走原路径。页表帧在该根存活期间只追加，撤映射保留中间表。换根时缓存随存储一起换。命中仍由 map_l0_slot 验证归属、权限及空槽。将来若释放中间表或改变分块大小，需同步修改这项约束。[user_vm.rs](../../kernel/src/mm/user_vm.rs) 增加堆打洞、跨表和重复映射测试。
- 两架构共用 Rust 代码，保留 RV64 和 LA64 的页表编码及各自 TLB 刷新路径。按现有单核互斥约定工作。没有根据测例、用户指令或执行进度选择路径，没有提前执行下一次调用、改写用户 PC、计时、环境、测例或判分逻辑。合规判断依据用户转述的组委会通知，未经组委会单独确认。

## 隔离实验

远端 p40.ki2XI2tf 下 change46.py 变换 full44c 副本，p46-各目录执行 bash go quick 和 bash repeat。按公开脚本计算四列 libcbench、三项进程和八项文件系统分数，三轮分别对各子集及总和取中位数。p45s-control 总和 233.66454。阶段记录保留五位小数便于复核，微小差值不代表稳定增益。

| 方案 | libcbench | 进程 | 文件系统 | 合计增量 |
|---|---:|---:|---:|---:|
| hash 短名哈希 | −0.00339 | −0.00009 | +0.00145 | −0.00169 |
| pool 私有节点 | −0.00139 | −0.00009 | +0.02606 | +0.02393 |
| slot 一律标记墓碑 | −0.00094 | −0.00003 | +0.01238 | +0.01228 |
| heap 堆查找 | +0.12598 | −0.00008 | −0.00400 | +0.12231 |
| heap-guard-page | +0.15840 | −0.00143 | −0.00282 | +0.15403 |
| heap-guard-l0 | +0.21782 | −0.00295 | −0.00251 | +0.20967 |
| word 按字找 NUL | −0.00064 | −0.00005 | −0.02303 | −0.02418 |
| heap-cow-page-l0-pool | +0.23963 | +0.00130 | +0.02665 | +0.26836 |
| 加 word 和 portable | +0.31404 | +0.05470 | +0.03564 | +0.40423 |

选取 heap-cow-page-l0-pool 整理并补测试。guard 对保留页额外判断，cow 直接将堆查找前移，page 优化尾部，l0 缓存末级表。slot 有碎片和单列下降，word 独立下降，portable 改变全局编译选项且此前上下文切换存在退化风险。短测不能替代完整盘。保留 Phase 44 已记录的原盘 hello 脚本路径和执行格式问题，shell 分数不能证明全部子进程成功。

more46.py 在 full46 副本比较第二轮短测。整理后的 prod 增量 +0.27029，展开短名扫描 expand +0.26393，批量堆缺页首项也使用缓存 batch +0.26078，叠加扩大到 16/64 页的 batchramp +0.26835，缩至 4/8 页的 batchslow +0.24196。均未超过 prod，保留原 8/32 页策略。

## 第一版正式配置本地对照

| 套件 | 完整盘 full44c | 完整盘 full46 | 独立 perf44c | 独立 perf46 |
|---|---:|---:|---:|---:|
| libcbench | 148.73648 | 148.98029 | 148.72980 | 148.97386 |
| lmbench | 272.86440 | 272.88589 | 272.87848 | 272.89923 |
| iozone | 159.32398 | 159.32404 | 159.32405 | 159.32416 |
| cyclictest | 31.98162 | 31.98039 | 31.98173 | 31.98051 |
| netperf | 39.54008 | 39.54008 | 39.53910 | 39.53884 |
| iperf | 47.60948 | 47.60833 | 47.60985 | 47.60853 |
| 合计 | 700.05603 | 700.31902 | 700.06302 | 700.32514 |

完整盘增加 0.26299，独立性能计划增加 0.26212。功能按 2094 估算为 2794.31902，距 2802 还差 7.68098，未送测。完整盘四列 libcbench 都上升，前六项合计增加约 0.23265，lmbench 文件系统增加约 0.01975。两套四列 252 项名称相符且均为正值。

存在局部下降。完整盘 lmbench musl-rv 68.25842 → 68.25510。glibc-rv 的 10 KiB 创建吞吐在完整盘、独立性能和三轮短测中位数分别下降 3.07%、0.32%、0.76%。musl-rv 的同项在前两次下降 2.82% 和 6.66%，短测上升 5.06%。不能据此保证每个文件大小都更快。两份计划的 cyclictest glibc-rv NO_STRESS_P8 都从 3 增至 4.875 微秒。iperf 两次也微降。RV64 的 kernel_end 从 0x81393000 移至 0x81395000，根命名空间可用页由 248920 变成 248918，与镜像增加 8 KiB 一致。LA64 仍为 248825 页。两端的资源回收检查均通过。

## 第一版证据与复核

- 在 f163a2d 之上的未提交工作树，保留 Phase 40 暂存状态及 Phase 44 工作区。仓库根目录执行 `find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum`，本机与 full46 均为 `4cf76979da7c11081367ab83b24cf28e4ed3117ed6f44662a94f0cf7b7b07edb`。原树备份 /tmp/gens46/base.tar，逐文件比较仅上述四个源文件不同。
- 本机 /tmp/gens46/check 记录 cargo fmt --all -- --check、cargo test --lib --config config/cargo.toml --offline --locked（392 通过）、python3 -B -m unittest discover -s tests/regression（36 通过）、两目标默认、contest、disk-suite 六组离线 Clippy -D warnings，以及工作区和暂存区 diff --check。
- 沿用 Phase 40 官方只读盘、容器 8d501be54f4d、nightly-2025-05-20、QEMU 10.0.2 单核 1 GiB。性能与完整盘 icount shift=1,align=off,sleep=off，rtc base=utc,clock=vm。远端上述目录中 full46、perf46、probe46、timer46 分别执行 bash ../launch all、perf、probe、timer，日志在对应 out/status 和 out/*.serial.log。完整盘各 24 组、各 1672 次 ELF 执行，27 项探针及 clean make all 通过，重建两内核 SHA-256 与完整盘一致。timer46/logs/la-itimer.zBiS5bQY 的双端真实中断测试、stack46 执行 bash go timer 的 logs/exec-stack.kiWb3Bwn 中 83 页堆清零、fork 隔离和跨页参数测试均通过。
- 本机 /tmp/phase40-check.fBffTTQh 的 score.py 传入 full44c full46 perf44c perf46，functional.py 传入 full46，compare45.py 分别比较同类型计划，fs46.py 检查文件子项。公开判分脚本的 basic、busybox、lua、libctest、LTP 原始计数 368、216、36、790、20487。两份 functional.json 经 cmp 一致，SHA-256 为 bf6d5a9a540c25f16154e75f84f4c65b30186521047492d8023793b91bf48b09。沿用基线已有的 basic mount 非零退出等限制，不能推断全部 Linux 语义正确。

## 分离复查

将 perf46/out/job1-perf.sh 的套件列表缩为 cyclictest，在 p46-cycfull44c、p46-cycfull46 运行 bash go quick 和 bash repeat，保留原脚本及两个 libc。候选三次 glibc-rv NO_STRESS_P8 均为 4.625 微秒，基线均为 3 微秒。四列总分中位数由 31.98171 降至 31.98067。完整盘的八个线程中第 0 和第 7 个最大值分别由 3 变为 7 和 14 微秒，另六个仍为 3。不能把这项重复差异计成随机误差。已将第一版四文件差异单独保存在本机 /tmp/gens46/phase46.patch，摘要 df73f1d749b695ad6a5bb363d164224b6fece91bddb9e54166000d529dbcfe15，经原树正向及候选树反向 git apply --check。

为分离这项差异，用同一 cyclictest 计划和两个架构，分别记录首轮 glibc-rv 的 NO_STRESS_P8。下面除 mm 外均含 RAMFS 改动，远端目录前缀为 p46-cyc。单轮筛选只用于淘汰候选。微秒结果反映该虚拟时钟下的实际线程唤醒，未证明具体的调度因果链。

| 候选 | 微秒 |
|---|---:|
| pool 仅 RAMFS | 3 |
| mm 仅第一版全部内存优化 | 4.625 |
| nopage 去掉分块尾部查找 | 4.875 |
| page 只加分块尾部查找 | 3.125 |
| heaponly 堆优先及直接索引 | 3.25 |
| index 保持原顺序，仅加堆索引 | 3.25 |
| index-l0 | 3.875 |
| index-page-l0 | 4.625 |
| l0 | 4.625 |
| l0-page | 4.75 |
| heap-guard-l0 | 4.875 |
| demand 仅在需求缺页使用堆索引 | 3 |
| cowidx 仅在写时复制使用堆索引 | 3.25 |
| batchonly 仅扩大连续窗口 | 3 |
| tailidx 仅需求缺页使用一次偏移检查 | 3 |
| bothidx 两处都使用一次偏移检查 | 3 |

最后五项用 narrow46.py 构造。p46-demand、cowidx、tailidx、bothidx 的同口径三轮短测增量分别为 0.08115、0.07026、0.07554、0.12969。选择 bothidx 进一步验证，撤回第一版的查找顺序、分块尾页和末级表缓存改动。没有为了修改时序而添加空转、对齐填充或按应用切换策略。

## 第二版实现与复核

相对 Phase 44 仅修改 ramfs.rs、user.rs 和 user_vm.rs。保留第一版 RAMFS 改动及堆打洞测试。在 resolve_demand_fault 和 resolve_cow_fault 的原堆查询位置调用 UserHeap::fault_index。用 wrapping_sub 得到候选偏移，通过切片 get 合并边界检查。低于堆起点的地址会产生大偏移，越界或记录地址不符均退回原二分。堆中记录按地址排序，撤映射留下的洞不会被直接索引误认。不改变页表、预分配、调度和用户态可见时钟。

未提交源码摘要 `180f1ab86a88be37d66721d3c1373f70fc03ee75d99ace0467ea0ac9c7216521`，本机和远端五个任务一致。两次格式检查分别发现 let-else 排版和单文件 rustfmt 版本参数不符，按项目 edition 重新格式化。本机 /tmp/gens46/checkb3 记录同一检查序列通过，391 项 Rust、36 项 Python、六组 Clippy。比第一版少一项随末级表缓存一起撤回的测试。

- p46-cycfinal 单独运行三次，同项均为 3 微秒。STRESS_P8 为 6.5、3.375、3.375 微秒，首轮较高。四列总分中位数 31.98172。独立 perf46b 的 glibc-rv 四项 2、3、2、3 微秒，与 perf44c 一致。
- 同一命令和盘的 perf46pool 只含 RAMFS 优化，六套计 700.09065，比 perf44c 高 0.02763。perf46b 加上堆索引后再高约 0.10601。独立计划的六套合计分别持平或上升，但存在单项波动，例如 musl-la 1 KiB 文件创建从 364528 降到 344845 次/秒。
- probe46b 全部 27 项通过，clean make all 双端与 full46b 构建逐字节摘要一致。专项日志在 stack46b/logs/exec-stack.oorufGkB 和 timer46b/logs/la-itimer.2G1TZY5Q，双端通过。复现方式沿用第一版，目录改为对应 b 后缀。

### 最终结果

| 套件 | full44c | full46b | perf44c | perf46b |
|---|---:|---:|---:|---:|
| lmbench | 272.86440 | 272.89102 | 272.87848 | 272.90819 |
| libcbench | 148.73648 | 148.83559 | 148.72980 | 148.83227 |
| iozone | 159.32398 | 159.32398 | 159.32405 | 159.32420 |
| cyclictest | 31.98162 | 31.98162 | 31.98173 | 31.98173 |
| netperf | 39.54008 | 39.54009 | 39.53910 | 39.54036 |
| iperf | 47.60948 | 47.60955 | 47.60985 | 47.60990 |
| 合计 | 700.05603 | 700.18185 | 700.06302 | 700.19666 |

full46b 耗时 2098 秒，两端各 24 组和 1672 次 ELF 执行，资源回收检查通过。根命名空间可用页恢复至基线 RV64 248920、LA64 248825。functional.py 的五套四列输出经 cmp 与 full44c 相同，摘要同上。compare46b.py 核对两计划的项目名称、lmbench 与 libcbench 252 项正值以及分数。两计划各六套汇总均未下降。完整盘 glibc-rv 的 cyclictest 四项仍为 2、3、2、3 微秒。

完整盘增量约 0.12582，按功能满分折算 2794.18185，距 2802 约 7.81815，未实现 2 至 3 分目标。主要来自 libcbench 前六项合计 +0.10049 和文件系统 +0.02563。完整盘仍有子项下降，例如 glibc-rv 10 KiB 创建由每秒 223558 降至 216759，musl-rv 的 lmbench 列合计由 68.25842 降至 68.25748，glibc-rv 的 pthread_create_serial1 在两种计划都略慢。无法保证每项均不回退。后续应单独统计线程启动时堆查找失配及文件写入分配成本，保留对调度延迟的独立检查。
