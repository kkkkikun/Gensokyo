# 跨工具交接检查点

最后更新：2026-11-22，Codex。用户决定在 Codex 与 Antigravity 之间持续切换，采用共享工作树＋本文件，不做原生会话迁移。当前没有运行中的构建、测试或远程命令；Codex停在本检查点，等待用户指定的下一工具接手。尚未开始浮点现场实现。

## 接手与交回协议

1. 使用同一工作树：WSL `/home/kikun/Competition/core/Gensokyo`；Windows `\\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。先读根 AGENTS.md，再读本文件、最新阶段与相关设计；核对 git status、HEAD、实际diff（含未跟踪文件），区分本次交接后新增的改动。不要只clone远程：大量最新成果尚未提交。
2. 用户已经授权自主实现、调试、服务器测试与文档维护；不依赖MiniMax。不要恢复旧AgentHub/heartbeat、创建新的委派目标或重新索取已有实现授权。Git提交仍逐次授权：本轮新改动没有commit/push许可，禁止擅自暂存、提交、推送、改写历史或提交比赛平台。原候选发布授权不自动延伸。
3. 一次只有一个工具写工作树；接手时先确认没有另一方仍执行的工作。进度说明写清正在做什么，保留所有已有改动，不reset、stash、清理未知文件或覆盖未读成果。若发现本文件之后有新改动，先审查，而不是恢复到本文件描述的旧状态。
4. 每完成可验证阶段，就更新设计、debug-log、AI使用、来源与阶段索引，并同步更新本文件的检查点。不要等额度耗尽才写。没有改动/新问题时不重复无关回归；单失败→相关机制→核心→里程碑，不每次全跑LTP。
5. 切出前停在安全边界：不再启动新任务；收齐正在运行任务的真实结果。若必须带着任务交接，写清工具/进程ID、原run ID、最后输出、如何只观察原任务，不能重复启动或把未完成说成完成。不能因聊天结束删除证据。
6. 交回时更新下列动态区，并给用户一小段提示词指向本文件。区分亲自观察、上一执行者报告与未验证推断；不将AI工作描述为开发者独立掌握。新接手者继续承担架构、错误/回收、实际证据与文档兜底。

## 当前动态检查点

### 代码与发布

- 分支main，HEAD：`0b3a76ab3c44ed50772bc764e69a880fef6eaae8`，此前初步候选已发布。当前工作树有大量修改与未跟踪文件，暂存区为空；没有新commit/push。
- 最新源代码包括RAMFS组件原包/许可与隐藏文件备份、有界RAM后端、统一VFS/增量root、可写文件syscall、pipe/阻塞恢复、LTP小批工具。不要遗漏未跟踪的 `vendor/{axerrno,axfs_ramfs,axfs_vfs,lock_api,scopeguard,spin}`、`config/vendor-hidden` 对应内容、fs模块、pipe、测试脚本与文档。
- 仓库身份/remote只允许本仓库配置；不要设置global Git身份或远程。原GitLab认证由用户完成，禁止读取/复制/打印凭据。
- 本轮交接仅更新本文档、索引与AI记录，无功能代码修改；最后完整功能验收见下面快照。根AGENTS.md是项目规范，本文的状态记录不是提交授权，也不能覆盖用户后续新指示。

### 真实进度

- 默认 `contest`：单hart，RV整数用户态、静态ELF/PIE/真实解释器、私有fork/协作调度/exit/wait、FD/共享偏移、增量RAM新文件跨程序与组持有、stat/getdents、私有mmap/munmap/mprotect、线程登记/有限robust清理、pipe2/read/write/writev阻塞/EOF/NONBLOCK/默认SIGPIPE。
- 原始固定发布盘RV musl/glibc两个basic组均 **25通过、6失败、1用户fault**，不是官网分数。失败execve/getppid/mount/munmap/times/umount，mmap fault；源夹具最近一次仍是此前24/7/1，本轮没有重跑源夹具，不能称其已25。
- 最新254项宿主测试、默认/contest双架构Clippy与构建、真实pipe/进程/恢复/线程/FD回归通过；额外配额公平性反例通过。脚本契约WSL27项通过，不能混写为服务器内核测试。
- 首批LTP：原始发布盘exit01/getpid01/getppid01 × musl/glibc六个未改ELF，经明确记录的子集FS/运行库适配尝试。已由解释器/页预算拒绝推进到U态启动；最终六项均cause2非法指令，未出现测试主体结果，无LTP通过数。
- LA仅内核/公共模块构建与既有内核回归，没有用户/PCI执行链；known LA NX XFAIL保留。不要把RV或共同库结果算作LA basic。

### 首要下一阶段：完整浮点用户现场

入口先读：`docs/stages/2026-11-22-pipes.md`、`docs/design/pipes.md`、`kernel/src/arch/riscv64/user.rs`、相邻user汇编与trap、`kernel/src/user.rs`、`kernel/src/process.rs`、`kernel/src/user_probe.rs`。

现有UserContext只保存32个整数寄存器/PC，返回固定FS-off；**没有浮点实现进行中**。LTP readelf为double-float ABI，trap记录bc22/aca2/b920解码为c.fsdsp/c.fsd，符合FS-off阻塞。解码只针对trap值，尚未做完整原ELF PC对应反汇编，不将这一点写得更强。

下一工具应先审查状态布局、汇编栈/偏移、trap入口/返回、fork复制与异常清理，再设计f0–f31/fcsr初始化、保存恢复与双进程隔离；不能只打开FS位或给测试名特例。选定有理由的当前工程方案，不声称未经论证的全局最优。增大Context后要核对UserEvent大小断言、汇编偏移、内核栈、克隆和资源回收，LA差异如实记录。先做真实定向FP/fork/隔离与异常探针，相关核心通过后重跑同六项LTP，再按真实harness阻塞推进exec/共享映射/信号/proc等。

本轮通用resident启动预算已从64页改为256页（1MiB，main+interpreter+stack），仍做总量/地址/权限检查；测得LTP load页103–237，另加16页栈。不要重复诊断为旧64页预算，亦不要取消上限。

### 关键证据入口

完整源归档SHA、命令、产物与失败矩阵在 `docs/stages/2026-11-22-pipes.md`，先读该文件再看原始日志；下列不是已提交版本。

- `run.3d00958e`：最终254门、双Clippy/构建、pipe/process/resume/thread/FD；归档 `c1d1417b81393c512ed2634c4119ca8cd85122941b37f9d68c42f4261b7a124f`。
- `run.9fc9edde`：额外公平性真实probe，normal children4/reaped5、pipe阻塞3次，另一个程序全阻塞后TimedOut并回收；归档 `9b26679d7fd20860b042a7a325709b0cf38d3d62b103b04be61e60c29d42d407`。
- `logs/remote/run.07feaadf/logs/platform-probe.wZ1hcR5X/`：原始盘完整66程序；`adjudication-414e638b/summary.json` 为匹配tag原checker的两组25/6/1。原始58个exit0不是58项通过，原盘SHA前后不变。归档 `4418c4ada103766c72b5eb9d6805a02f4f65c9941f54f439291f804b583fc4b6`。
- `logs/remote/run.28c3c370/logs/ltp-probe.3fHXSESH/`：最新六项LTP的summary/case串口/readelf/ELF与库SHA、实际boot-plan、实际`kernel-rv.probe`；归档 `b44b2b71e27b12b32aacdc2028264918c71202c83f15c7a5b6ae0180c88bc12e`。真实probe内核SHA `938819c067b6f1a25747a4f71482219e59cf21044d068725d0e0d3df93b2a3c0`，不是目录外恢复后的默认内核。
- 早期构建cfg失败、pipe输出交错被checker拒绝、LTP路径/64页预算拒绝全部保留；不要以最后成功覆盖旧实验。
- `logs/officer/` 是用户此前官网导出，属于较旧19项候选，缺少平台产物摘要，不能当本轮25项官网成绩。

### 运行器与服务器约束

- 重型构建/QEMU测试继续在既有学校服务器固定比赛镜像中执行，不无关安装/拉镜像/改全局环境，不特权，不清理证据。现有私有 `config/remote.env` + WSL SSH；不要打印连接参数、密钥或凭据，不另从Xshell文件提取认证。
- 镜像：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`；容器8CPU/16GiB/离线/非特权、nightly-2025-05-20、QEMU10.0.2；官网已提供的RV/LA实际命令均1GiB/smp1，RV MMIO/LA PCI块设备。默认单hart，不自行改SMP或声称支持多核。
- 复用 `scripts/remote-native.ps1` 固定任务和现有资产验证/临时SSH租约逻辑；WSL `scripts/remote.sh` 可用的固定任务另见case表。两者任务能力并不完全一致，LTP/原盘资产入口以native runner为准。WSL接手者先确认可调用的PowerShell版本/入口，不重新配置SSH或改镜像。
- 常用任务：`pipe-check` / `pipe-probe` / `check`；`ltp-probe -AssetRun run.adadeec1`、`platform-probe -AssetRun run.adadeec1`。AssetRun指复用经SHA验证的公开原压缩资产，不是重新执行那个run。不要复制旧任务以代替结果不确定的任务；`-RecoverRun`只观察/取回原结果。
- LTP probe临时配置与子集FS/库别名是明确的测试环境适配。脚本结束恢复默认boot-plan并重建默认双产物；不要把probe kernel SHA和最终默认kernel-rv混用。不是原盘完整平台环境，不在每次小改后全跑LTP。
- 本机可以做只读审查、格式化、轻量脚本契约/离线日志判定。所有结论记录实际执行位置；只有文档变化时不重复无关内核回归。

## 下一次交回时必须更新的字段

请按事实覆盖上面的动态检查点，旧阶段证据放入独立阶段文档保留；至少写：

- 最后工具/日期、当前HEAD/分支、dirty/暂存状态、本轮修改与未跟踪文件；是否有明确范围授权的commit/push及其实际结果。
- 已完成机制、实际diff/关键调用路径审查、设计取舍、不变量、错误/回收/unsafe与双架构边界。
- 每次有效run ID、源码归档SHA、实际命令/配置/镜像、通过/失败/超时/未运行及完整日志；区分组件/源夹具/原始盘/官网和LTP启动/主体结果。
- 仍存在的失败/否定结论、尝试过但未采纳的方法，下一件聚焦任务及其验收条件。
- 进行中的进程或远程任务和只观察方法；若没有，明确“无”。没有执行过的事项不能填已验证。
- 同步更新docs/design、debug-log、ai-usage、references和documentation索引；不得改写上游/其他工具贡献为自己或开发者独立完成。

给用户的回传短句可以统一为：

> 请在同一Gensokyo工作树继续。先读AGENTS.md和docs/handoff.md，核对当前diff及交接后的新变动，再接续其中下一阶段。不要回滚未提交成果，不自动commit/push，不重复启动已进行的远程任务。此次交接后的补充：〔填写本轮实际结果或必须由用户处理的事项〕。
