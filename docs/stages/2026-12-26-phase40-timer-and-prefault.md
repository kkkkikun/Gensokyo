# Phase 40 · 定时中断边界自查与匿名页清零

## 目标和结论

用户转述的组委会群发通知要求自查内核发起、投机性改变用户测例正常流程的实现。结合区域赛下发《评审准则进一步说明》第五、七部分，本阶段采用更严格的边界。用户程序自行执行计算循环。内核可以优化真实的内存映射、文件读写、调度与系统调用，不因定时采样命中用户指令而替用户完成计算。此处为项目自查判断，未取得组委会针对本项目的书面裁定。没有依据把其他队伍的榜单变化归因于某段代码。

实验从 `74aaec8` 开始。自查时 HEAD 为 `f163a2d`，期间文档变更未改变内核基线。首次撤除循环卸载后、调度修复前的 `git diff -- kernel/src | sha256sum` 为 `0d72083f97108f317c4d9568e6bf378b0ca81814b9f907b89ebf3e77dd8215fb`。Run 22 的 2815.1168 只属于历史送测版本。工作树修改不会改变已送测的代码。

## 自查和修正

1. 从 `arch/{riscv64,loongarch64}/watchdog.rs` 到 `trap.rs` 再到 `process.rs` 追踪，旧版可在用户定时中断读取指令、推算寄存器与内存，并把返回 PC 移到循环后。单纯说明通用性、等价性或没有按名称特判不足以消除这项风险。删除两端探测定时器、系统调用后重装探测、`try_in_trap_loop_offload`、整个 `loop_offload.rs`、专属扫描/规约原语、缓存写保护和 VM/RAMFS 失效钩子。没有保留开关。测试数量减少包含已删除模块的测试，历史实验另存于 Phase 39 记录。
2. 对照 `ade22b1` 检查两端定时器和现场保存。预算耗尽按原机制退出，闹钟移交调度器，提前到达的中断恢复原现场。RV64 的 `sepc` 与 LA64 的 `ERA` 在正常系统调用完成时前进 4 字节，异常恢复、信号递送、系统调用重启与线程切换各自遵循上下文约定。RV64 保留 DTB 检测、Zbb 自检和 Sstc 计时器，缺少 Sstc 时走 SBI。LA64 保留原生定时器与 LASX 清零。对照命令为 `git diff ade22b1 -- kernel/src`。
3. 从 `user_elf.rs` 删除仅向特定命令目录注入的 `GLIBC_TUNABLES`，恢复 libc 默认分配器与线程栈缓存策略。检查启动清单、ELF 入口、双架构陷入汇编和用户 PC 赋值点。根据用户确认保留两项已披露的兼容措施。双架构 `libctest-musl` 由 shell 逐行读取盘中两份清单，执行原程序并传入 `-t 30`。LA64 的 `cyclictest-musl` 通过 `LD_PRELOAD=/etc/la-sched-compat.so` 将四个调度函数转发到实际系统调用 118–121。此项改变动态符号绑定，源码见 `kernel/src/la_sched_compat.rs`，未将其描述为组委会已批准。
4. 保留 `file.rs::fast_read_regular_multipage` 中按页对齐的 RAMFS COW 读取。帧借用和目标页安装都成功后才返回字节数，否则回退复制路径。写入隔离由已有 COW 维护。未新增按测例选择路径的处理。
5. `kernel/src/mm/user.rs::resolve_anon_vma_batch` 只合并同批相邻、独占的物理帧，遇到断点及批末分别清零，首个用户 PTE 可见前完成。分配窗口、回收和缺页权限保持原有行为。RV64 使用已有 Zicboz 或标量清零，LA64 使用已有 LASX 或标量清零。新增 `anonymous_batch_zeroes_fragmented_partial_allocation_only`，在只剩 2+3 个脏帧时请求 16 页，检查五页全部清零、相邻哨兵没有被覆盖、第六页未映射和帧守恒。首次测试误用无 user 位的权限得到 NotUser，修正夹具后通过。

## 已放弃的实验

收到通知前尝试过周期确认、解码失败退避、模式预处理缓存及短前缀覆盖检查。周期检测在短测退分。更改探测间隔的实验部分有收益，但都依赖已撤销的内核接管用户循环机制，下列短测不能用作当前结果。512 组字符串差分测试及跨页案例只验证候选算法，已随模块移除。

同一官方镜像，`nightly-2025-05-20`，QEMU 单核 1 GiB，`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，只读发布盘。短测独立启动 libcbench，先 musl 后 glibc。每架构每库均校验 27 项名称、顺序和时间。以下每项仅一轮，启动顺序和探测落点会影响结果。

| 远端目录 | 改动 | 四列合计 |
|---|---|---:|
| base | 未修改基线 | 167.3338 |
| period | 周期猜测后逐块确认相等，已撤销 | 166.8401 |
| defer | 解码失败有限退避 | 167.3598 |
| plan | 叠加搜索预处理复用 | 168.2432 |
| batch | 再合并物理连续页清零 | 167.4173 |
| guard | 收紧前缀覆盖判断，整理预处理分支 | 167.5237 |
| vary | 仅远端试验，改变热探测重试间隔 | 167.5610 |
| stagger | 仅远端试验，冷探测间隔小幅错开 | 168.5289 |
| adaptive | 仅远端试验，缩短冷探测退避 | 170.1374 |

短测总分不能代替分列检查。例如 plan 的 musl-rv 从 39.2981 降到 38.7057。单项耗时假设不能直接换算为上线增益。仅凭一次短测无法归因于某个函数，也不选择分数最高的一次冒充回归结果。

## 复现入口

远端实验目录为项目下 `p40.ki2XI2tf/<目录>/out`，旧版完整盘及六套件在 `p37-work/out/p39-m3-final`。保留构建脚本、串口及校验摘要，不提交原始日志或二进制。各任务使用分离源码副本。短测的 `quick.sh` 与性能任务的 `job1-perf.sh` 会在副本中生成启动计划，禁止在主工作树中直接运行。完整盘使用原始启动计划，经 `build-default.sh` 编译和 `job2-24g-s1.sh` 执行，再用 `scripts/check-default-entry.py` 核对。探针入口为 `job3-probes.sh`。

公开判分仓库 `oscomp/autotest-for-oskernel@d1bb3a3c`，按串口的 GROUP START 与 GROUP END 分段后送入对应的 `kernel/judge/judge_<suite>-<libc>.py`，逐条累加 score。新旧两轮须按相同启动计划配对。官网排名、线上镜像复测与评审合规裁定不在本地验证范围内。

## 定时信号回归与最终源快照

撤除路径后在 `timerclean` 额外执行 `bash scripts/la-itimer-probe.sh`。RV64 控制用例仍把已有周期计时器支持判作不支持，忙循环用例则实际触发 `process.rs:10987` 取模除零。核查旧版同一调度分支可见该取模早于 Phase 39。根因是 `reap_orphans` 执行后，送达致命信号可能使最后一个线程退出，僵尸进程仍让 `proc_high` 非零。修复在取模前发现 `thread_high == 0` 时重新进入回收阶段，不构造虚假的可运行线程。

`timerfix` 先验证了处理函数内退出。最终 `timerreturn` 中的处理函数只保存信号号并返回，原程序须从被打断的忙循环恢复，核实收到 14 且单次计时器已解除。RV64、LA64 各 5 个场景通过，含周期设置、读回和解除、fork 不继承、忙循环与睡眠的默认终止、阻塞后解除及捕获后返回。未验证周期计时长期漂移。串口和校验留存在 `timerreturn/logs/la-itimer.fvY5xbuD` 与 `timerreturn/out/status`。

- 2026-12-27，未提交，`git diff -- kernel/src | sha256sum` 为 `af74fd547dae78f1b86b5e8122864816b992044dc95f56f2bc2279e879803019`。本地及 `fullfix`、`perffix`、`probefix`、`timerreturn` 的 `find kernel/src -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum` 均为 `94d0c96962224b046430a48754dc345fb1a067d3260cd7dd7a6e9e1cc2586f23`。前两个任务启动后只加强了独立的 C 探针，该程序未编入内核。
- 本地 `cargo fmt --all -- --check`、`cargo test --lib --config config/cargo.toml --offline --locked`（388/388）、`python3 -B -m unittest discover -s tests/regression -p 'test_*.py' -v`（36/36）、`cargo clippy --config config/cargo.toml --offline --locked --target <target> [--features <feature>] -- -D warnings`（两个目标各默认、contest、disk-suite）及 `git diff --check` 通过。日志在本机临时目录 `phase40-check.fBffTTQh/fixcheck`。
- 发布盘构建 SHA-256 为 RV64 `3c041e88ec8d00d0c3286ee0b97bd95d6f09f8a379302e1924828fd6374455f6`、LA64 `a27860cd20efb63ed925e6aab36abe53a5a9e3580e0c30561fa2476347c00251`。实验使用官方 Docker 镜像 `sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。

## 最终回归

- `probefix/out/status` 记录 27 个探针和洁净 `make all` 通过，用时 296 秒。两端内核与 `fullfix` 的 SHA-256 一致。
- `perffix` 六套件独立启动，两端 QEMU 均正常退出，用时 625 秒。Phase 38、Run 22 对应源码与当前修订版的离线六项合计分别为 700.00982、720.87121、700.02205。其中 libcbench 分别为 148.70600、167.07503、148.71736。与 Run 22 同计划相比总计下降 20.84916。不能从不同源码组合的单轮结果推断合并清零本身的收益。
- 完整盘按架构、libc 和套件拆分串口，以公开脚本逐组解析，比较 Run 22 对应离线日志与本次的完整结果数组。basic、busybox、lua、libctest、ltp 共 20 组逐项一致。按 glibc-la、glibc-rv、musl-la、musl-rv 排列，basic 原始 score 各 92，busybox 各 54，lua 各 9，libctest 为 179、177、217、217，LTP 为 5192、5142、5089、5064，共 20487 个通过项。原始计数不能直接相加作为官网功能分。LTP 另对照各用例的通过、失败、损坏、跳过和警告计数，含跳过项的结果也一致。离线脚本在本机临时目录 `phase40-check.fBffTTQh/{functional,score}.py`，三套完整盘原始日志分别在远端 `p37-work/out/p38-final`、`p37-work/out/p39-m3-final`、`p40.ki2XI2tf/fullfix/out`。

### 完整盘六项离线复算

| 套件 | Phase 38 | Run 22 对应离线版本 | Phase 40 |
|---|---:|---:|---:|
| libcbench | 148.71449 | 167.47569 | 148.72637 |
| lmbench | 272.83935 | 275.36871 | 272.84627 |
| iozone | 159.32395 | 159.31432 | 159.32396 |
| cyclictest | 31.97795 | 31.98023 | 31.98161 |
| netperf | 39.53982 | 39.53175 | 39.53983 |
| iperf | 47.60949 | 47.60304 | 47.60926 |
| 合计 | 700.00505 | 721.27373 | 700.02730 |

相对 Run 22 离线基线下降 21.24643 分，其中 libcbench 下降 18.74932，lmbench 下降 2.52244。libcbench 四列按上文顺序为 39.38373、39.02307、35.85506、34.46451。相对 Phase 38 合计高 0.02225，iperf 低 0.00023。单轮微小差值不足以证明有稳定提分。性能无回退目标未达到。后续应独立测量正常缺页和文件复制路径的收益，保持用户计算与控制流不变。

`fullfix/out/status` 最终为 SUCCESS。QEMU 耗时 2116 秒，两端退出码 0。`24g-s1-{riscv64,loongarch64}.summary.json` 各记录 24 组、1672 次 ELF 执行，顺序和磁盘摘要与基线一致，工作负载及资源回收校验通过。basic 的 mount 仍有既有的 `Exited(-100)`，默认入口检查器的 `upstream_checker_ran` 为 false。上面的公开判分脚本是另行离线执行的。没有重新送测。
