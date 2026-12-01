# 默认构建与配置化启动组

## 2026-11-30 lmbench 预算扩至 1200 s 与活动页表根缓存

为应对 QEMU TCG 宿主抖动下 `lmbench` 22 次 `init_timing()` 自动校准偶发回退至 `1,000,000 µs` 引发的 900 s 看门狗超时，将 `boot_plan.rs` `MAX_BUDGET_SECONDS` 由 `900` 扩至 `1200`，同步调整双架构 `config/boot-plan*.conf` 中 `lmbench-musl`/`lmbench-glibc` 预算至 `1200 s`（预算总和由 4460 升至 5060），不向基准传入 `ENOUGH` 等环境变量；同时在 `user.rs`/`process.rs` 引入 `ActiveRoots` 消除同进程 `UserEvent` 系统调用的冗余页表切换与 TLB 刷新，并修复空路径 `*at` 误触 `refresh_proc`。[阶段记录](../stages/2026-11-30-lmbench-active-roots.md)

## 2026-11-29 默认 24 组及 LTP 178 例

双架构默认各执行 24 个组。两套 libc 的 LTP 组各选 178 个原盘 ELF，每例预算 15 秒。名单按配置顺序执行，使用现有的 32 KiB 计划大小与每组 256 项上限。原保留的 164 例在前，新增 14 例由默认入口检查器验证有序运行、退出和 Summary。[阶段记录](../stages/2026-11-29-default-ltp-178.md)

## 2026-11-28 默认 14 组及 libc-bench

两份默认计划在 iperf 后追加两个原盘 libc-bench 组，各组预算 90 秒。计划仍在堆上一次可失败预留组空间，上限增至 14。验收要求每组 27 条正数计时并在 END 后退出 0，记录完整默认 QEMU 运行时间。本轮双架构分别为 181 秒和 176 秒。[阶段记录](../stages/2026-11-28-phase3p-default-libcbench.md)

## 2026-11-27 默认 12 组及计划存储

在 Netperf 后追加两组原盘 iperf3，每组预算 45 秒。检查器要求子测全通过且组 END 后才完成进程族回收，保留期限回收的外层结果。`Plan` 在堆已初始化后一次可失败预留最多 12 个组，组字段仍借用原配置，组内绑定计数维持 8。计划解析成功后才打开设备；64 KiB 启动栈和保护页保持。[阶段记录](../stages/2026-11-27-phase3n-default-iperf.md)

## 2026-11-27 双架构默认 10 组及 Netperf

计划容量为 10 组、每组最多 12 个 LTP 名称，仍限制输入为 4096 字节。两份默认计划追加两个 Netperf 组，扩展两组原盘 LTP。每个 Netperf 命令预算 20 秒。目录及 LTP 预算按 ELF 生效。RV64 使用 musl soft-float 可选解释器绑定，LA64 将 glibc 的 `/usr/lib64` 限于 Netperf 组。真实原盘通过 10 组，最小盘仍只运行两组，空盘无组。下文保留此前设计与证据。[阶段记录](../stages/2026-11-27-phase3m-default-netperf-ltp.md)

## 2026-11-26 双架构默认 8 组入口与组作用域绑定

- 默认 [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf) 扩展至 `MAX_GROUPS = 8` 满载配置：保留前四组 `basic-{musl,glibc}`、`ltp-{musl,glibc}`，追加 `busybox-musl`、`busybox-glibc`、`lua-musl` 与 `lua-glibc` 四条 `group-command`（每组 `90` 秒预算）。
- `boot_plan.rs` 新增组作用域只读绑定指令 `bind-group LABEL /at /source` 与 `bind-group-file LABEL /at /source`：声明必须在目标 `group*` 之后，禁止覆盖全局绑定或同组重复挂载点，且单组 `全局绑定数 + 组内绑定数 <= MAX_BINDINGS (8)`（LA64 峰值 `3 + 3 = 6`）。当最小测试盘缺少对应 `command.executable` 时，[disk_suite.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_suite.rs) 仍跳过该组而不报错，保持 `contest-boot.sh` 最小夹具盘 `groups-run=2` 兼容。
- 为防止后序 BusyBox `dmesg` 重放污染串口测试协议判定，[console.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/console.rs) 为 `Log::append` 的内核输出行增加 `kernel: ` 前缀并截断跳过满环残余首行，同时将 `#### OS COMP TEST GROUP START/END`、`RUN LTP CASE` 与 `FAIL LTP CASE` 改走不写日志环的 `console::protocol`。详细验证见[默认 BusyBox/Lua 阶段记录](../stages/2026-11-26-default-busybox-lua.md)。

## 2026-11-26 带参数的启动命令

`group-command LABEL ABSOLUTE_DIRECTORY BUDGET_SECONDS ABSOLUTE_ELF [ARGS...]` 明确选择一个 ELF。首个参数固定为配置的程序路径，后续 token 原样进入初始 `argv`。配置使用空白分词，参数无引号、转义或展开。cwd 使用配置目录，预算使用原单调时钟。整个计划仍限 4096 字节和八组，显式命令至多 128 个 argv 项。显式命令可共用 cwd，各组标签唯一。

`disk_suite::run_plan` 将显式命令和目录发现交给同一批次执行、预算与回收路径。`RunOptions` 借用已验证命令，`build_args_stack` 复制 ELF 名称和参数到独有用户页。显式命令只打印内核日志 `boot command`，组标记由真实脚本输出。官方原盘探针在服务器快照生成两份 libc 启动计划并恢复默认配置。现有默认 Basic/LTP 和目录发现入口沿用此前策略。[原盘阶段记录](../stages/2026-11-26-busybox-lua.md)

## 2026-11-19 初始默认启动策略

2026-11-19。此前make all只产启动内核，disk-suite全盘找ELF会误选交互程序。本阶段改为默认contest入口，以可审阅的config/boot-plan.conf选择目录、标签与预算；不含单个测例白名单、期望输出或成功判定。

## 当前策略与不变量

配置初始两项：basic-musl对应/musl/basic，basic-glibc对应/glibc/basic，各5秒程序预算。目录/标签依据固定ref 8b58dd16…的Makefile.sub、scripts/basic/basic_testcode.sh及顶层Makefile后缀规则，属于bootstrap配置，不是syscall特判。当前不支持shell/argv参数/cwd，其他测试组未配置，不宣称已运行。

boot_plan纯模块借用输入、固定8项数组，无堆分配。最多4096字节，整份校验后才claim块设备：拒绝未知指令/额外字段、重复标签或目录、非规范绝对路径（点段/重复分隔符/尾斜杠）、不安全标签、非1..300秒预算和空计划。标签仅字母数字/下划线/连字符，最长64字节，不能借标签注入协议行。include_bytes把非隐藏配置纳入构建依赖与交付树。

discover_directory只枚举选定目录的直接普通文件并按ELF魔数选择；子目录不递归，跳过数单列。文件系统/分配/损坏错误与限额仍保留，不把拒绝项改为通过。共享run_batch与原发现探针复用同一装载/预算/回收循环；TaskTable跨组存活但每项结束live必须0。组缺失、无法读或没有候选时只报告not run，不伪造空组运行；有尝试时输出原约定START/END。资源计数异常停止并失败关机，不继续依赖可能损坏的状态。退出计数和原checker断言保持分离。

make all默认FEATURES=contest，明确FEATURES=可构建旧启动模式；已有探针仍显式传feature，不改变其受控语义。RV默认无需initrd或额外内核启动参数，从唯一块盘读计划目录。LA默认生成ELF、正常启动/关机并明确报告user/PCI路径未实现；没有LA成绩。没有自动Git提交或平台上传。

## 证据与范围

同一dirty源码归档 `511dae58bb176e1d6707cf21bdfb20f356a91dd5d12bc8304bd102398b5634f8`，基线HEAD7b6965e、原固定镜像/nightly/8CPU16GiB/smp1/非特权：

- run.nVMEMi8V：205宿主、默认/contest双目标Clippy，未附加FEATURES的make all；自制/musl/basic及/glibc/basic目录在同次QEMU分别执行六例、原checker均通过，PID跨组不同、页/堆/live恢复，坏ELF拒绝后继续；未选定的根目录死循环文件没有执行。空盘无组标记，无盘双架构启动/关机正确。
- 同轮还用新复制的盘提供readonly=off，附加VirtIO网络设备及UTC RTC，仍能在8候选中找到唯一block（另一个present设备非block）、两组原checker均通过；软件只读路径未改盘摘要。复制盘限定项目logs内，容器仍--network=none，无host端口转发。它验证设备组合，不是网络栈或磁盘写入能力。证据logs/remote/run.nVMEMi8V/logs/contest-boot.WoA3FerH/及platform/。
- run.iszGwRoD：18项Python契约检查、过滤隐藏路径后的独立845文件源树/空target实际编译disk-suite和新的默认contest双ELF，33项原内容恢复及ELF头检查通过；无私有env/旧binary/旧缓存。它与上条同归档，实际runtime和过滤构建证据互补，不用构建代替执行。
- run.WbftVwk3：同归档首次32项基础集合收集（含execve辅助test_echo）。31项进入U、clone因合法稀疏文件被格式层拒绝而not_run，另辅助程序独立运行。23失败、1用户fault、1not_run、6有机制证据通过、1unsupported；原checker单独全通过数为7。QEMU正常关闭，逐项资源恢复；任务退出1是存在真实未完成项，证据取回0。完整summary/每项串口/checker在logs/basic-baseline.zcs1PDGL/，详见../basic-baseline.md。

两组夹具刻意复制相同的adapted官方源ELF（-static -no-pie --build-id=none），只证明目录/协议/生命周期，不证明不同musl/glibc运行库或平台预编译镜像。未取得真实完整预编译盘验证，没有平台成绩、LTP或LA用户态。默认入口已接通，首次提交验收仍有上述缺口，原双架构basic目标未完成。

## AI与提交草案

Codex直接实现、审查计划/目录边界和跨组生命周期、服务器验证并撰写文档；原装载器和用户态涉及MiniMax。未暂存/提交，不归开发者独立掌握。

```text
feat(boot): run configured disk groups from the default build

Validate a bounded external boot plan and select direct directory ELF files.
Emit real group boundaries around the common serial loader; preserve missing
groups, refusal, timeout and resource-failure outcomes. Keep LA limitations
explicit and preserve development feature overrides.

Validation: 205 host tests, dual-target Clippy/builds, two six-case upstream
groups, unrelated-ELF exclusion, empty/no disk, readonly/writable copies with
network/RTC presence, filtered-source fresh-cache builds and partial basic
baseline. No precompiled-platform image, LTP/LA user or score claim.
Codex implemented/tested/documented; earlier work involved MiniMax.
```
