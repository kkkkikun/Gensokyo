# 跨工具交接检查点

最后更新：2026-11-22，Antigravity（Gemini 4 Hydrogen）。用户决定在 Codex 与 Antigravity 之间持续切换，采用共享工作树＋本文件，不做原生会话迁移。当前没有运行中的构建、测试、定时器或远程命令；RV64 用户浮点现场已实现并通过服务器核心/LTP再探针/原盘对照验证，交由 Codex 接手后续阶段。

## 接手与交回协议

1. 使用同一工作树：WSL `/home/kikun/Competition/core/Gensokyo`；Windows `\\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。先读根 AGENTS.md，再读本文件、最新阶段与相关设计；核对 git status、HEAD、实际diff（含未跟踪文件），区分本次交接后新增的改动。不要只clone远程：大量最新成果尚未提交。
2. 用户已经授权自主实现、调试、服务器测试与文档维护；不依赖MiniMax。不要恢复旧AgentHub/heartbeat、创建新的委派目标或重新索取已有实现授权。Git提交仍逐次授权：本轮新改动没有commit/push许可，禁止擅自暂存、提交、推送、改写历史或提交比赛平台。原候选发布授权不自动延伸。
3. 一次只有一个工具写工作树；接手时先确认没有另一方仍执行的工作。进度说明写清正在做什么，保留所有已有改动，不reset、stash、清理未知文件或覆盖未读成果。若发现本文件之后有新改动，先审查，而不是恢复到本文件描述的旧状态。
4. 每完成可验证阶段，就更新设计、debug-log、AI使用、来源与阶段索引，并同步更新本文件的检查点。不要等额度耗尽才写。没有改动/新问题时不重复无关回归；单失败→相关机制→核心→里程碑，不每次全跑LTP。
5. 切出前停在安全边界：不再启动新任务；收齐正在运行任务的真实结果。若必须带着任务交接，写清工具/进程ID、原run ID、最后输出、如何只观察原任务，不能重复启动或把未完成说成完成。不能因聊天结束删除证据。
6. 交回时更新下列动态区，并给用户一小段提示词指向本文件。区分亲自观察、上一执行者报告与未验证推断；不将AI工作描述为开发者独立掌握。新接手者继续承担架构、错误/回收、实际证据与文档兜底。

## 当前动态检查点

### 代码与发布

- 分支 `main`，HEAD：`0b3a76ab3c44ed50772bc764e69a880fef6eaae8`，此前初步候选已发布。当前工作树有大量修改与未跟踪文件，暂存区为空；无任何新 `commit`/`push`。
- 工作树包含之前跨阶段的 `vendor/{axerrno,axfs_ramfs,axfs_vfs,lock_api,scopeguard,spin}`、`config/vendor-hidden`、`fs`、pipe 与 LTP 探针工具，以及本阶段 `fp-context` 新增/修改内容：
  - 内核：`kernel/src/arch/riscv64/{user.rs,user.S,trap.rs,trap.S}`、`kernel/src/{user.rs,process.rs}`
  - 测试与远程脚本：`tests/user/{fp-dirty.S,fp-state.S,fp-helpers.S,fp-fork.c,fp-clean-after.S}`、`scripts/{fp-probe.sh,check-fp-probe.py,remote.sh,remote-native.ps1}`
  - 文档：`docs/design/fp-context.md`、`docs/stages/2026-11-22-fp-context.md`，以及同步更新的 `docs/{design.md,design/user-context.md,debug-log.md,ai-usage.md,references.md,documentation.md,roadmap.md,ltp-plan.md,handoff.md}` 与 `README.md`。
- 仓库身份/remote 只允许本仓库配置；不要设置 global Git 身份或远程。原 GitLab 认证由用户完成，禁止读取/复制/打印凭据。
- 根 `AGENTS.md` 是项目规范，本文状态记录不是 commit 授权，也不能覆盖用户后续新指示。

### 进行中的进程或远程任务

- **无**。所有构建、本地 regression、服务器任务（`run.UALpfQw1`、`run.5BoagOGv`、`run.364395ce`、`run.e0228781`）均已结束并取回产物与日志，没有挂起的后台进程或定时器。

### 真实进度

- **默认 `contest`（RV64）**：单 hart，除既有整数现场、ELF/PIE/动态解释器、私有 `fork`/`clone`/协作调度/`exit`/`wait`、VFS/RAMFS/FD/`pipe2`/阻塞恢复、私有 `mmap`/`munmap`/`mprotect` 与 `AT_RANDOM` 外，现已完整实现 **RV64 用户浮点现场**（`UserContext` `528B` / `TrapFrame` `560B` / `TRAP_STACK_SIZE` `16384B` / `UserEvent` `<= 608B`）：
  - `riscv64_enter_user` 与 `riscv64_unwind_to_kernel` 显式擦除硬件 `f0`–`f31`/`fcsr`；`riscv64_resume_user` 恢复完整 64 位 FP 与 `fcsr` 后以 `FS=Clean` 返回。
  - `riscv64_trap_entry` 按 `sstatus.FS` 分流：U 态进入保存 `f0`–`f31`/`fcsr` 并清 `FS=Off`，保证 Rust S 态严格无浮点权限；S 态 trap（`FS == Off`）跳至 `.Lskip_fp_save` 用 `sd zero` 清零 `TrapFrame` FP 槽位而不执行浮点指令，消除递归 `cause=2`。
  - `fork()` 按值复制 `parent.context`（含 `f0`–`f31` 与 `fcsr`），子进程与父进程跨调度/pipe 同步/子进程故障完全隔离。
- **回归与核心验收（全部通过）**：
  - `run.UALpfQw1`（`bash scripts/remote.sh fp-check`）：`fmt --all --check`、254 项宿主测试、默认与 `contest` 双架构 Clippy（`-D warnings`）、`fp-probe.sh`（故障/超时清零、首进 33 槽全零、跨 `RESUME`/`SP=0 yield`/`File` 99 个非零 slot、`-march=rv64gc -mabi=lp64d` C/汇编双任务 `frm`/`fflags`/`fork` 继承与隔离、`fp-clean-after`）、`process-probe`、`resume-probe`、`pipe-probe`、`probe-user`（含 `trap-nested` `frame-size=560`）与 `make all` 全部通过。
  - `run.5BoagOGv`（`bash scripts/remote.sh smoke`，同源码归档）：46 项通过、2 项已知 `loongarch64/paging-noexec` XFAIL、`release`+`debug` `user-probe`、`trap-nested` 与 `check-elf.py`（核验 `kernel-rv` 为 soft-float ABI）全部通过。
  - WSL 本地 Python 回归（`python3 -m unittest discover -s tests/regression -v`）：27 项通过（脚本/日志契约，不充当内核测试）。
  - 另修正 `scripts/remote-native.ps1` 在非 TTY Windows PowerShell 5.1 下被 OpenSSH stderr 提示误中止的 bug（新增 `Invoke-Native` ＋ `-T`/`RequestTTY=no`；保留原失败 `run.8e0812a9`/`run.abe9eb04`）。
- **固定原始发布盘 `platform-probe`（`run.e0228781`＋本地 pinned `4b40ee92` checker）**：66 程序观察 `58 exited_zero_unjudged / 6 failed_exit / 2 faulted`，RV `musl`/`glibc` 两组仍各 **25 通过、6 失败、1 用户 fault**（`execve`/`getppid`/`mount`/`munmap`/`times`/`umount` 失败，`mmap` fault），原盘 SHA `95973543...` 前后不变，无回归。
- **首批 6 项未改写 LTP 再探针（`run.364395ce`，子集 FS/运行库适配＋probe boot-plan，非官网完整环境）**：**6 项全部消除 `cause=2` 启动浮点异常**（`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`，仍不计为平台通过）：
  - `/musl/ltp/testcases/bin/exit01`：完成 `fork`/`wait`（`children=1 reaped=2`），输出 `exit01 1 TPASS : exit() test PASSED`；因 syscall `135`（`rt_sigaction`）36 次 `ENOSYS` 触发 `tst_sig.c:215 TWARN`，`Exited(4)`。
  - `/musl/ltp/testcases/bin/{getpid01,getppid01}`：`TBROK: Failed to open FILE '/proc/meminfo' for reading: ENOENT (2)`，`Exited(2)`（`unsupported=2 first=123 last=29`）。
  - `/glibc/ltp/testcases/bin/{exit01,getpid01,getppid01}`：`context resumptions: 17`、`unsupported=0`，停在动态链接器 `libc.so.6: cannot stat shared object: Invalid argument`，`Exited(127)`。
- **LA 与其他未实现项**：LA 仍仅有内核/公共模块构建与既有内核回归，没有用户态、FPU 或 PCI 执行链；已知 `loongarch64/paging-noexec` XFAIL 保留。RV 尚无共享/COW/按需 VM、`exec`、信号（`rt_sigaction`）、`/proc/meminfo` 或完整多线程/`futex`。

### 建议下一阶段（Codex 接手方向）

1. **优先定位并修复 `glibc` 动态链接器 `libc.so.6: cannot stat shared object: Invalid argument`**：`run.364395ce` 显示 `glibc` 3 项 `unsupported syscalls=0`，说明不是缺失系统调用号，而是已实现的文件路径/符号链接/`fstatat`/`fstat`/`statx` 分支返回了 `EINVAL`。建议先查 `logs/remote/run.364395ce/logs/ltp-probe.vTG3rSnm/serial.log` 与 `kernel/src/file.rs`、`kernel/src/fs/{vfs.rs,ramfs.rs,overlay.rs}`，定位后以定向文件回归＋6 项 `ltp-probe` 验证。
2. **围绕真实阻塞按收益排序推进系统调用**：
   - `musl exit01` 仅差 `rt_sigaction`（135）即可清除 `TWARN`；
   - `musl getpid01/getppid01` 需最小 `/proc/meminfo`（或对应 `tst_memutils` 依赖）；
   - 原盘 `basic` 尚余 7 项缺口（`execve`/`getppid`/`mount`/`munmap`/`times`/`umount` 与 `mmap` fault），可结合得分与 LTP 通用度评估先后。
3. **验证纪律**：若修改内核代码，服务器跑核心/smoke（`bash scripts/remote.sh ...`）并用 `scripts/remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1` / `platform-probe` 对照；始终保持内核 `S` 态 `FS=Off` 与默认/probe 工件隔离，不伪造未执行的通过结论。

### 关键证据入口

完整归档 SHA256、命令、被测产物哈希与 6 项 LTP 对照表见 `docs/stages/2026-11-22-fp-context.md`（以及前置 `docs/stages/2026-11-22-pipes.md`）：

- `docs/design/fp-context.md`、`docs/stages/2026-11-22-fp-context.md`：RV64 FP 设计依据与本阶段完整验算表。
- `logs/remote/run.UALpfQw1/`：归档 `dfe1fe08830a33d36f42ceb8a04cfbd7a68298548122c678782c44ab80a7bbd7`，`fp-check` 全套（含 `logs/fp-probe.UJ5BVFzX/` 与 `logs/probe-trap-nested.log`）。
- `logs/remote/run.5BoagOGv/`：归档 `dfe1fe08...`，`smoke`（46+2 XFAIL、`release`+`debug` `user-probe`、`trap-nested`、`check-elf.py`）。
- `logs/remote/run.364395ce/`：归档 `f99f3c407e2e2e412b02b2746fa7328e7d233d681fa65eb3f723f65709f226d2`，`ltp-probe`（`logs/ltp-probe.vTG3rSnm/{summary.json,inputs.sha256,serial.log}`；`kernel-rv.probe` SHA `ce3b50016d6a8df36b115a149dfef5cd388cca2662f660b2f0a422973f76c31c`）。
- `logs/remote/run.e0228781/`：归档 `cc091955d25f0320133559d12c13218ca1d387233e4429394853bf24dc121ce2`，`platform-probe`＋`logs/platform-probe.z0GJi43w/adjudication-70bc040b/summary.json`（RV 两组各 25/6/1）。
- 保留失败记录：`logs/remote/run.8e0812a9/` 与 `logs/remote/run.abe9eb04/`（PS5.1 非 TTY stderr 问题，已修复并回归通过）；前置记录 `run.07feaadf`、`run.28c3c370`；`logs/officer/` 为较旧 19 项官网导出。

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
