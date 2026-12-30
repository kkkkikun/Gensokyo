# Phase 52 · 单核所有权与调度入口拆分

基线为 a045edfe6cac3f9a132d78517c50289fa6d563b3 上的 [51H 暂存快照](2026-12-29-phase51-vm-pipe.md)，本阶段仅在工作区修改。目标是在保持默认单核行为的前提下，为双架构后续副核接入划出执行权和回收边界。当前没有启动副核或允许多核并发访问 Family。

## 变化与不变量

[所有权表](../design/single-hart-ownership.md) 登记 20 个手写 Sync 实现、静态可变对象、汇编全局和后续同步要求。静态检查首次发现 memory::pin_pool 内的 POOL 未登记，现已补上。该测试不证明并发安全。

- A 抽出 task/dispatch.rs 的纯策略和 process/dispatch.rs 的执行、事件分类、计时结算和正常回收。尝试在 pipe::try_write_cow 内禁用借页，导致已有非对齐 COW 接口测试失败，弃用。
- B 改在 file.rs 的读写分派选择是否借页，底层接口与原测试保持不变。把实时索引和完整就绪扫描移出 process::run，确认同优先级游标、启动优待、RT 截止和自恢复计费规则。
- C 将实时唤醒和索引更新集中到 RealtimeIndex。整轮槽扫描使用已知小于 bound 的起点和偏移，一次减法完成回绕。对 1 至 64 及 127、256、400、512 槽穷举起点和偏移，与取模比较。陷阱交接后依然以实际返回槽结算。
- A 至 C 的零预算诊断版本在 select01 的命名 FIFO 上报告 EBADF。O_RDWR 同时具备读写能力，file.rs 原判断拒绝所有能读的端点。独立探针在 C 的 RV 默认路径复现 writev 失败，在零预算路径复现 write 失败。D 对两个调用都检查写能力，另验只读端点拒绝写入。用例在 pipe-bulk.c 的非计时版本中运行。
- B/C 零预算版本的 LA cyclictest-glibc 还出现组超时。D 的 serial-dispatch 只关闭汇编批处理、陷阱内直接换线程、调度尾部 I/O 快捷交接和文件层管道借页，允许有预算的当前线程 Rust 操作。它仍在单核上执行。未改用户测例、判分和超时设置。

## 复现入口

内核快照按仓库根目录 find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum 计算。工具目录 os52-run 在仓库外，留有快照、回放脚本、判分结果和串口证据。
- 52A 306b9096d63f026f9b322044f42f67965a537eb8dbbfc793abf284c0b76fc2df
- 52B 78de70ecfa5f85be27bf88beff5d90ae383f8e0fb9f5ea8233bfe0e6395f1bb6
- 52C 2702852f1a641ba7640970da1510c209116b91e58348c4762f8389f4ca20eb53
- 52D 015bbeb380f6e707339fa17b5150455fb058b74dbb27f766820cc88eef811263

### 验证环境与本地检查

51H 的 kernel/src 摘要为 159c86f2cae2f0affd6e49257325910d2908577dbfdcdfc35304beadd9eceb18。52D 默认 RV64、LA64 内核 SHA-256 分别为 10c9819e61d0f55e43d694cafba2687cc69e7bc7f71b8f23fbe1d85acb085d47、95d2388c8afe847cbab33738c614340ca4ca3975f75fe709c26fef45228bd309。专项探针后干净重建与整盘二进制一致。日志见仓库外 ~/os52-run 下的 gated、probe52d/out/status、full52d/out/default-kernels.sha256。

- rustc 1.89.0-nightly (60dabef95 2025-05-19)。运行 cargo fmt --all -- --check、git diff --check 和 git diff --cached --check。cargo test --lib --config config/cargo.toml --offline --locked 默认与追加 --features serial-dispatch 各通过 404 项。python3 -B -m unittest discover -s tests/regression -p 'test_*.py' 通过 40 项。
- cargo clippy --config config/cargo.toml --offline --locked --target TARGET [--features FEATURES] -- -D warnings 的两个目标 riscv64imac-unknown-none-elf、loongarch64-unknown-none-softfloat 分别检查默认、contest、disk-suite、contest,serial-dispatch，八组通过。
- 分别 make all FEATURES=contest 和 make all FEATURES=contest,serial-dispatch 后运行 bash scripts/dispatch-probe.sh。两种配置在两端以 1、2、4 vCPU 跑 pthread，在单核跑 RAMFS 路径与 pipe-bulk，均通过。见 check52dfull 与 check52dserial。启动参数只扩大固件可见 CPU 数，不能验证副核栈和迁移。默认版另通过 27 组专项探针。
- 容器 8d501be54f4d，QEMU 10.0.2，virt、-m 1G -smp 1 -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm。沿用 51H 两端只读发行盘，完整盘用 virtio-net 用户网络，性能盘用 -nic none。隔离工作目录 out 下的 build-default.sh、job1-perf.sh、job2-24g-s1.sh、job3-probes.sh 保留构建及启动命令。诊断构建追加 serial-dispatch。

### 性能盘复测

在 ~/os52-run 运行 python3 -B compare.py perf52h perf52h2 perf52h3 perf52d perf52d2 perf52d3。h 为 51H 二进制复跑，d 为 52D 默认。每轮检查两个架构、两套 libc 的 392 行名称与基准值，再对各 delta.csv 的 new_score 求和。合计取逐轮总和的中位数。

|范围|51H 三轮中位数|52D 三轮中位数|差值|
|---|---:|---:|---:|
|RV64|350.070974|350.083790|+0.012816|
|LA64|351.609061|351.608044|−0.001017|
|合计|701.686792|701.694153|+0.007361|

51H 三次合计 701.686792、701.674395、701.692874，52D 为 701.695918、701.673507、701.694153。LA64 的微降与总分微升都小于各自基线的轮间极差。三轮数据不足以断言存在稳定提速，也无法保证每个子项零回退。

### 完整盘结论

52D 两个配置均通过 scripts/check-default-entry.py 的 RV64、LA64 各 24 组工作负载和资源回收检查。四份串口日志的 SHA-256 与对应 out/24g-s1-*.summary.json 一致。两套配置的 select01 在两端 musl、glibc 全部正常退出，诊断版 LA cyclictest-glibc 也完整结束。basic 每组仍有一次非零退出，iperf 每组仍有一次内层超时，与 51H 复跑相同。入口检查通过不代表所有子进程返回零。

在 ~/os52-run 运行 python3 -B compare.py full52d serial52d 和 python3 -B perarch.py full52d:full51h full52d:full52h。两种配置的功能判分结果与历史 full51h 逐项一致。耗时为双架构并行的 QEMU 墙钟时间，受宿主并发影响。

|版本与日志目录|耗时（秒）|392 项性能分|相对历史 51H|
|---|---:|---:|---:|
|历史 full51h|见基线记录|701.703199|0|
|51H 复跑 full52h|2309|701.708986|+0.005787|
|52D 默认 full52d|2328|701.725032|+0.021833|
|52D 诊断 serial52d|2008|686.511720|−15.191479|

full52h 复跑两端退出码均为零，独立判分功能一致，但该对照目录缺 tests/regression/basic.json，入口检查中断。历史 51H 的完整检查和两套 52D 的检查均成功。按历史功能 2094 折算，52D 默认合计 2795.725032，仅为本地估算。默认对历史 RV64 +0.012654、LA64 +0.009179，对复跑分别 +0.009441、+0.006605。个别分项有降幅，如 RV64 musl 的 0K 创建相对历史 −0.001150。诊断配置仅 lmbench 就减少 13.921246 分，不能作为发布默认值。

下一步先为双架构分配独立启动栈，验证逻辑 CPU 映射、上线握手与停驻。此前保留引导核对调度、页表和回收的独占权。关闭诊断特性即可恢复默认快路径，不能据此允许副核进入 Family。
