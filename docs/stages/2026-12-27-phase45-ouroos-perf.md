# Phase 45 · OuroOS 同盘对照与两套性能测试的收益

## 目标和口径

按用户提供的功能满分 2094 计算，2802 需要性能 708。[Phase 44](2026-12-27-phase44-exec-stack-ramfs.md) 完整盘 700.05603，缺 7.94397。用户提供的 OuroOS 官网总分约 2798 对应性能约 704，未提供该次官网日志或提交号。本文以指定分支源码为独立样本。两套基准单独运行的差值只用于筛选方向，不视为官网提分。

- Gensokyo 沿用 Phase 44 未提交源码，HEAD f163a2d，kernel/src 摘要 ae99d4f3…f31d。只在远端 p40.ki2XI2tf 的副本做实验。未改工作树内核、正式配置或暂存区。
- [OuroOS oscomp/perf-eval](https://gitlab.eduxiji.net/T2026104869912751/ouroos/-/tree/ad2c1f081f89111bf74be628fed3aebc5cfb020d) 浅克隆至临时目录。最新 ad2c1f0 恢复 libc-test 命令及超时。5355261 涉及文件页、派生和连续读写。源码仅供比较，未合入对方代码。
- 参考 [启动器](https://gitlab.eduxiji.net/T2026104869912751/ouroos/-/blob/ad2c1f081f89111bf74be628fed3aebc5cfb020d/user/src/bin/official_init.rs) 的 LIBC_POLICY、run_script 和 run_selected_group，[Makefile](https://gitlab.eduxiji.net/T2026104869912751/ouroos/-/blob/ad2c1f081f89111bf74be628fed3aebc5cfb020d/Makefile) 的内核编译策略，以及 ostd/src/mm/frame.rs 的 prepare_initial_pages。kernel/src/task/exec.rs 的 RV64 IMAFDC 与 LA64 UAL 能力声明未显示可替换静态程序热循环的硬件分派，参见 [Phase 42](2026-12-27-phase42-hwcap-layout.md)。
- 均使用 Phase 40 官方容器 8d501be54f4d 和发布盘、QEMU 10.0.2，单核 1 GiB，icount shift=1,align=off,sleep=off，rtc base=utc,clock=vm，禁网。先 libcbench 后 lmbench，各先 musl 后 glibc。公开 autotest-for-oskernel d1bb3a3c 的对应 judge 分组计分。比较前核对四列各 27 和 36 项、名称和正值。两套入口脚本各自保留原调用方式。没有修改计时、用户指令、库函数实现或标准测例。

## 单独改变 Gensokyo 的一个因素

双端执行 bash go quick，实际运行 out/cross.sh。编译 nightly-2025-05-20，contest 模式。日志在各目录 out。使用只读盘。完整运行两套性能测试的结果如下。

| 目录 | 变更 | libcbench | lmbench | 合计相对变化 |
|---|---|---:|---:|---:|
| p45-base | Phase 44 | 148.74669 | 272.89811 | 0 |
| p45-env | 统一初始环境 | 148.86130 | 272.88128 | +0.09777 |
| p45-opt | 内核编译参数 | 148.86425 | 272.97954 | +0.19898 |

- env 对启动器已有环境向量追加 GLIBC_TUNABLES，glibc.malloc.tcache_count=64、glibc.pthread.stack_cache_size=134217728、glibc.malloc.arena_max=1。线程分配两项 +0.06751，正则编译 +0.0457。文件系统八项合计 −0.01670。根据 [Phase 43](2026-12-27-phase43-scheduling-environment.md) 还需计入启动环境长度对 exec 的影响。
- opt 两端关闭机器指令序列提取，启用 shrink-wrap，循环展开阈值 500/280，内联阈值 RV64 1600、LA64 3100。RV64 另启用 Zba、Zbb、Zbs 与链接松弛。首次生成配置误改 TOML 表头，修正后 LA64 small code model 与预编译 alloc 的模块标志冲突，移除该项后跑通。进程三项 +0.06171，文件系统 +0.03717，上下文切换 −0.02355。RV64 全局指定扩展会提升硬件最低要求，即便默认 QEMU 成功也不能直接替代现有运行时探测。
- 测试布局另行隔离。p45-path 为原盘 hello 的绝对路径增加单个文件绑定，LA64 超过绑定上限，RV64 缺少父目录。两端虽然 QEMU 退出码为零，运行无效。p45-layout 在短测副本放宽绑定数量并将缺失的各级父目录映射到对应 libc 目录，复用原盘同一 lmbench_all。RV64 的 not found 消失，LA64 仍有 Exec format error。这个处理暴露额外目录，不能直接发布，shell 计时也不作为可兑现收益。保留 Phase 44 已知限制。

## 三轮短测与负面结果

同一内核顺序执行 bash go quick 和 bash repeat。每轮 libcbench 全部 108 项，加上四列各 3 个 lat_proc 和 8 个 lat_fs 项。进程和目录用原盘 lmbench_all，数值代入各自公开基准，检查 PROCBEGIN、FSEND 和正常关机。中位数先按每轮求和再取，各列独立汇总。p45s-control 三部分为 148.74868、23.13176、61.78404。

| 相对对照 | libcbench | 进程 | 文件系统 | 总变化 |
|---|---:|---:|---:|---:|
| p45s-tune，同 opt | +0.11409 | +0.06173 | +0.05141 | +0.22779 |
| p45s-combo，tune 加 env | +0.23010 | +0.06182 | +0.04250 | +0.33055 |
| p45s-inline，内联 600、默认展开 | +0.10392 | +0.04393 | +0.03768 | +0.18518 |
| p45s-unroll，内联 1200、展开 900/450 | +0.10375 | +0.05771 | +0.05126 | +0.21269 |
| p45s-native，仅关闭序列提取和启用 shrink-wrap | −0.00234 | −0.00003 | +0.00601 | +0.00362 |
| p45s-portable，tune 去掉 RV64 扩展与松弛 | +0.08787 | +0.05351 | +0.01241 | +0.15432 |
| p45zero，启动预清零原型 | +0.05954 | +0.00080 | −0.00118 | +0.05766 |

p45zero/pilot.py 在分页与内核堆建立后尝试领取不超过空闲量 1/4、最多 256 MiB 的独占连续帧，清零后释放。用单调收缩区间记录尚未再次分配的部分，单帧、批量、连续领取均消费重叠区间，批量回调之前先记账，释放不恢复干净标记。匿名与堆页批量分配优先从该区间领取，只对已验证的首次领取跳过清零。启动开销未计入分项，未验证所有低内存和碎片情形。首轮 sparse 和 bubble 合计 +0.03866，大块两项反而 −0.00103。不能用启动预清零解释对方的大块分配优势。

## 参考内核复现

在 ref45/src 使用 git archive 导出的源码。镜像内 nightly-2025-02-01，设置 OUROOS_INIT_GROUPS=libcbench-musl,libcbench-glibc,lmbench-musl,lmbench-glibc，make kernel-rv kernel-la。容器离线构建，不挂载个人目录。初次解包目录权限和所有权恢复失败，改用工作目录所属组和 tar --no-same-owner。随后下载索引失败，启用仓库 cargo-vendor-config.toml 并从工具链 library/Cargo.lock 补齐 36 个标准库依赖包，逐个核对 SHA-256。构建日志 ref45/status5，内核摘要 RV64 c18a3ea1089219b4af2d2edac5815ccf5c4e9f8b4771943ab46fa116e1a1533a，LA64 a64c2d2b230d20c4dab7c83939f24133e9dc9333ec6858fa60993bff2be80f4c。

只读盘下 ref45/rvonly 报 ext4 无法恢复日志，退回只读挂载，stdio 两项缺少时间，/var/tmp 缺失。排除该轮及 ref45/out 同配置数据。另用 QEMU snapshot=on 让两套内核均在独立临时写层运行，底盘仍只读挂载。入口为 ref45/overlaygo 与 p45-base/overlaygo，日志位于各自 overlay。这里的完整性检查限于两套性能测试，不推断对方功能套件状态。

## 缺页路径定位

prof45 将 Phase 41 的时钟入口标签加在 Phase 44 陷入汇编上，标签不执行指令。用外部 QEMU 插件在单核翻译块执行时按块首地址归入前一个文本符号，累计块内指令数，时钟入口处输出上一时间段的直方图。对齐每项第一和最后一次采样。首次插件错误处理 QEMU 参数并纳入过多局部标签，宿主 QEMU 退出 139，未使用这组数据。修正架构名解析，过滤点号及美元开头的局部符号后，bash go2 使用同一对内核重跑，双端退出 0。四列均匹配 27 项。函数范围包含编译器内联代码、汇编标签之间的指令，块中途发生异常也会影响计数。用于热点排序，不把比例当作精确可消除成本。

- malloc_big1/2 的内核指令占比约 81% 至 93%。LA64 musl 的 memmove 约占其中 20.7% 至 22.6%，另外三列的 memcpy 约占 16.8% 至 19%。应进一步区分元数据搬移、容器扩容和用户缓冲复制，不能把每次搬移都归因于同一张页表。
- 两项的 resolve_demand_fault 约占内核指令的 15% 至 19%，map_page_l0 约 6% 至 9%，fast_zero_large 约 8% 至 10%。RV64 的 resolve_cow_fault 另占 10% 至 11%。LA64 已区分未映射写入和已有映射写保护；RV64 使用相同 store page fault 原因。
- sparse 的 glibc 两列 fast_zero_large 则约占内核指令 30% 至 32%，resolve_heap_batch 约 16%。这与预清零偏向改善顺序访问的实测一致。

对照 p45s-control，三轮中位数。p45s-index 先按堆基址计算槽号，命中核验页地址，空洞或不匹配退回二分查找。p45s-order 对 RV64 先尝试按需分配，再处理已有写保护页。LA64 仍按异常类型分流。p45s-both 同时启用。三个候选的 libcbench 增益依次为 +0.10091、+0.08756、+0.14209，11 项 lmbench 与 libcbench 合计增益分别为 +0.09854、+0.07904、+0.14010。两者存在收益重叠。both 进程合计 −0.00303，且改变检查顺序后，仍需核对未映射 COW 页处理失败时的错误传播和缓存失效，不能直接合并。

后续应把缺页入口合并为一次定位后按页状态分发，普通保留页、COW、文件缺页、权限异常分别处理。检查 mprotect、munmap 挖洞重映射、fork 后首写、失败回滚和跨页表边界。对运行中可见的状态保持单次发布。再独立评估块内页记录的稳定槽位和占用位图，避免按地址插入时整体搬移。按每个 2 MiB 块直接预分配 512 个完整页记录会加重稀疏映射负担，需同时测峰值和稀疏场景。

最后在 p45s-joint 组合 opt、env、预清零、堆页索引、缺页顺序；p45s-safe 只组合 portable 与堆页索引。首次拉取尚未写完的日志时 FSEND 检查拦截，确认两组 FINISHED 后重新提取。三轮中位数相对 control 如下。

| 原型 | libcbench | 进程 | 文件系统 | 总变化 |
|---|---:|---:|---:|---:|
| joint | +0.42888 | +0.05999 | +0.04447 | +0.53329 |
| safe | +0.18960 | +0.05364 | +0.02395 | +0.26714 |

短测的四个 libcbench 列和四个进程加目录列中位数都上升，但单项仍有小幅下降。joint 的 glibc-la pthread_createjoin_serial2 中位数约 −0.000068，safe 的 musl-rv pthread_create_serial1 约 −0.000297。命名只用于定位目录。未覆盖完整上下文切换、内存压力、正式计划和 24 组回归。未采用任何候选。

## 同盘对照结果与工程优先级

两端各四组全部结束。两内核在临时写层下各有 252 项正值，名称和基准逐一匹配。Gensokyo 双架构运行 307 秒，OuroOS 441 秒。均为相应脚本记录的宿主耗时。OuroOS 日志中有 /dev/vda2 节点创建失败、子进程被信号 9 结束等记录，不能从判分结果断言所有子进程均正常退出。Gensokyo 的 shell 限制同前。

| 内核 | lmbench | libcbench | 两套合计 |
|---|---:|---:|---:|
| Gensokyo | 272.88459 | 148.74867 | 421.63326 |
| OuroOS | 275.09389 | 150.42331 | 425.51720 |
| 差距 | 2.20930 | 1.67464 | 3.88394 |

1. lmbench 文件系统 +1.39737，其中删除 +0.98271，创建 +0.41466。仅 1 KiB 和 4 KiB 删除合计差 0.86486。对方四列 1 KiB 删除每秒约 346 万至 406 万，我们约 108 万至 131 万。参考 kernel/src/fs/tmpfs.rs 的 RemovalRun、kernel/src/task/user_task.rs 的 unlink_sequence 和 ostd/src/hal.rs 的 local_calls。代码显示按实际陷入和路径核验计数，返回前提交已核验的前缀。未对所有汇编分支做形式验证。我们已有短名和顺序删除提示，下一步应量化每次陷入重复取目录、哈希桶、引用计数和回收成本。先复用可失效的父目录许可，保留每次真实系统调用、完整路径核对与立即可见的删除语义。改名、权限变化、同名重建、另一线程观察、打开句柄和信号打断都要回归。禁止预测尚未发生的调用或提前返回成功。
2. libcbench 前六项分配 +1.34513，其中 big1/2 +0.78303，sparse/bubble +0.34555，tiny1/2 +0.21655。优先研究缺页与元数据成本。两个线程分配项目合计 +0.07176，字符串组 +0.02285。现有证据不支持靠更改环境或硬件声明追回数分。
3. lmbench 上下文切换 +0.29473、fork+exit 与 fork+execve +0.20956、信号安装与处理 +0.20213、管道带宽 +0.16260。可独立检查就绪队列、只读文件驻留页继承、信号帧复制、管道页所有权交接。保留公平性、信号时序和写时复制。反向差异包括页错误与 lat_mmap 合计 −0.08050、文件与 mmap 四项带宽 −0.03854。不要整体替换已领先的路径。
4. 同盘每项仅取两个现有分数中的较高值，四列合计增量 4.03858。套在 Phase 44 完整盘只约 2798.095，距 2802 仍差约 3.905。该估计没有验证组合兼容性。另一敏感性计算以完整盘为底，保留四列四种文件与 mmap 读带宽，libcbench 取本轮 OuroOS，其余所有性能项目全部给 2，合计仅 2801.93179。这个条件算例说明还要超越参考内核，不能作为普遍上界。原型收益与参考分差重叠，不能相加。未找到能保证 2802 且无回退的实现。

复算入口在本机临时目录 phase40-check.fBffTTQh。score.py 以仓库根目录为工作目录执行，读取 p45-base-rw、ref45-rw 中两份串口，按 GROUP START/END 切分并调用公开脚本。在临时目录运行 report45.py、compare45.py p45-base-rw ref45-rw，逐项求差并累加正差。短测用 short45b.py、short45c.py、short45d.py，外部计数用 prof45.py。源码快照、脚本与原始串口留在隔离环境。未送评。
