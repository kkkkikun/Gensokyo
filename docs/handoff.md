# 跨工具交接检查点

最后更新：2026-11-23，Codex接手中。已经核对Antigravity的实际FP/ABI源码、日志与默认产物SHA，保留所有未提交成果。先修复被阻塞SIGPIPE丢失的问题（run.85e67f89完整abi-check通过），再推进真实RAM所有权/六参数FileRequest/基础fcntl。当前唯一运行任务为native runner的ownership-check，run.bffb5bca，Codex exec session82009；OWNERSHIP用户probe已通过，整体任务尚未收尾，接手时只观察原任务，不重启。下方原Antigravity检查点暂保留供对照，当前变动以此段为准；本阶段结束会整理新的完整检查点。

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
- 工作树在已有 `fp-context` 与前置改动基础上，本阶段（`abi-compat`）新增/修改内容：
  - 内核：`kernel/src/fs/{procfs.rs,vfs.rs,mod.rs}`、`kernel/src/task/{signal.rs,mod.rs}`、`kernel/src/{mm/owned.rs,file.rs,syscall.rs,user.rs,process.rs,time.rs,user_elf.rs,disk_suite.rs}`、`kernel/src/arch/riscv64/{time.rs,trap.rs}`
  - 测试与远程脚本：`tests/user/abi-compat.c`、`scripts/{abi-probe.sh,check-abi-probe.py,remote.sh,remote-native.ps1}`
  - 文档：`docs/design/abi-compat.md`、`docs/stages/2026-11-23-abi-compat.md`，以及同步更新的 `docs/{design.md,design/user-context.md,debug-log.md,ai-usage.md,references.md,documentation.md,roadmap.md,ltp-plan.md,handoff.md}` 与 `README.md`。
- 仓库身份/remote 只允许本仓库配置；不要设置 global Git 身份或远程。原 GitLab 认证由用户完成，禁止读取/复制/打印凭据。
- 根 `AGENTS.md` 是项目规范，本文状态记录不是 commit 授权，也不能覆盖用户后续新指示。

### 进行中的进程或远程任务

- **无**。所有构建、本地 Python 回归、服务器任务（最终轮 `run.CLVMSN8o`、`run.UAh9cp91`、`run.rLFWu9JD`、`run.587c3586`、`run.88259493` 及前置/失败记录 `run.1gw98bMh`、`run.83675648`、`run.rvgrsda6`、`run.hY2PRtGj`、`run.tuggsBkm`）均已结束并取回产物与日志，没有挂起的后台进程或定时器。

### 真实进度

- **纠偏记录**：此前 `fp-context` 文档将 `run.364395ce` `/musl/ltp/testcases/bin/exit01` 触发的 36 次 syscall `135` 告警误称为 `rt_sigaction=135`。已核对 `/usr/include/asm-generic/unistd.h` 纠正：`134 = __NR_rt_sigaction`，`135 = __NR_rt_sigprocmask`。
- **默认 `contest`（RV64）本阶段新增能力**：
  - `newfstatat`（`79`）支持 `AT_EMPTY_PATH=0x1000`（含 `fd` 与 `AT_FDCWD=-100`）；`ioctl`（`29`）对合法 FD 返回 `-ENOTTY`（`-25`）、无效 FD 返回 `-EBADF`（`-9`），彻底打通 `glibc` `ld-linux-riscv64-lp64d.so.1` 动态装载 `libc.so.6`。
  - 只读合成 `/proc` 与 `/proc/meminfo`（`fs/procfs.rs`，基于 `FramePool::total_frames()*4` 与 `free_frames()*4` KiB 格式输出，零 per-lookup 堆分配，报告 `meminfo_len as u64` 与 `file.rs` 长度截断保持一致，写入/创建/删除返回 `-EROFS`）。
  - 单进程 `SignalState`（`task/signal.rs`：`134=rt_sigaction`、`135=rt_sigprocmask`，24B RV64 `struct sigaction`，`SIGKILL`/`SIGSTOP` 不可屏蔽/捕获，事务性用户内存校验，`fork_copy()` 继承，僵尸释放前 `clear()`，`SIGPIPE` `SIG_IGN`/阻塞返回 `-EPIPE`）与 `123=sched_getaffinity`（单 hart 掩码 `1u64`，返回值 `8`）。
  - `113=clock_gettime`（复用 `Timebase::now_timespec_signed`，支持时钟 `0|1|4|5|6|7`）、`261=prlimit64`（返回内核真实边界 `MAX_HEAP_BYTES`/`USER_STACK_BYTES`/`MAX_LIVE_PROCESSES`/`MAX_FDS`/`USER_VA_END-USER_VA_START`，校验 `cur <= max` 与非变更约束）、`writable-root` 启动时按需创建 RAM `/tmp`（`0o1777`），以及无 `CLONE_VM` 独立 `fork` 下支持 `CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID | SIGCHLD`（含无效 `ctid` `-14` 时 `table.exit()` 与资源完整回滚、`set_tid_address` 登记）。
- **回归与核心验收（全部通过）**：
  - `run.CLVMSN8o`（`bash scripts/remote.sh abi-check`）：`fmt --all --check`、257 项宿主单测、默认与 `contest` 双架构 Clippy（`-D warnings`）、`abi-probe`（覆盖 `AT_EMPTY_PATH`、`/proc/meminfo`、`ioctl`、`sched_getaffinity`、`rt_sigaction`/`rt_sigprocmask`/`fork` 隔离/`SIGPIPE`、`clock_gettime`、`/tmp` 读写删、`prlimit64`、`clone` TID 标志与 `-14` 回滚，`children=4 reaped=5`、`unsupported=0`、`frames=260939->260939`、`root namespace released` `balanced=true`）、`pipe`/`metadata`/`fd`/`fp`/`process` 五套探针与 `make all` 全部通过（`Status: 0`）。
  - `run.UAh9cp91`（`bash scripts/remote.sh persistent-check`）：27 项 Python 回归、`make check`、默认与 `contest,writable-root` 双架构 Clippy、`persistent-probe` 与 `make all` 全部通过（`Status: 0`，证明预建 `/tmp` 未破坏跨程序持久化与全命名空间堆回收）。
  - `run.rLFWu9JD`（`bash scripts/remote.sh smoke`）：46 项 QEMU 通过、2 项 `loongarch64/paging-noexec` XFAIL、`release`+`debug` `user-probe`、`trap-nested`、`check-elf.py` 与 `make all` 全部通过（`Status: 0`）。
  - WSL 本地 Python 回归（`python3 -m unittest discover -s tests/regression -v`）：27 项全部通过（`Ran 27 tests in 0.492s OK`，`run.UAh9cp91` 亦在容器内同步验证通过）。
- **固定原始发布盘 `platform-probe`（`run.88259493`＋本地 pinned `4b40ee92` checker `adjudication-0b059318`）**：66 程序 `58 exited_zero_unjudged / 6 failed_exit / 2 faulted`，RV `musl`/`glibc` 两组仍各 **`25 passed, 6 failed, 1 faulted`**（`execve`/`getppid`/`mount`/`munmap`/`times`/`umount` 失败，`mmap` `-95` fault），原盘 SHA `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8` 不变，无回归。
- **6 项未改写 LTP 再探针（`run.587c3586`，`logs/ltp-probe.kKm59nux`，非官网全环境，`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`）**：
  - `/musl/ltp/testcases/bin/exit01`：**`exited=0`**，`exit01 1 TPASS : exit() test PASSED`，`children=1 reaped=2`，`unsupported=0`、`frames=260939->260939`。
  - `/glibc/ltp/testcases/bin/exit01`：**`exited=0`**（首次跑通 `ld.so` + glibc `_Fork`），`exit01 1 TPASS : exit() test PASSED`，`children=1 reaped=2`，`unsupported=[1,278,278]`（`278=getrandom` 返回 `-ENOSYS` 后 libc 自行回退）、`frames=260939->260939`。
  - `/musl/ltp/testcases/bin/{getpid01,getppid01}` 与 `/glibc/ltp/testcases/bin/{getpid01,getppid01}`：均已越过 `/proc/meminfo`、`/tmp` `mkdtemp` 与 `clock_gettime`，全部停在 `tst_tmpdir.c:287: TBROK: chown(/tmp/LTP_...,-1,-38) failed: ENOSYS (38)`（`musl`: `unsupported=[3,176,25]`；`glibc`: `unsupported=[3,278,54]`）。
- **其他未实现项**：无异步信号投递/`rt_sigreturn`、无 `CLONE_VM`/futex/线程、无 `execve`、`fchownat`/`getgid`/`fcntl`/`getrandom`、无 `MAP_SHARED`、无 LA 用户态或 FPU。

### 建议下一阶段（接手方向）

1. **优先打通 `getpid01`/`getppid01` 共同阻塞（`176=getgid`/`177=getegid`、`54=fchownat`、`25=fcntl`、`278=getrandom`）**：
   - `tst_tmpdir.c:287` 因 `getgid`（`176`）返回 `-38` 后将其传入 `fchownat`（`54`），`musl` 清理/目录路径同时触发 `fcntl`（`25`），`glibc` 触发 `getrandom`（`278`，当前已有启动 CSPRNG `BootEntropy`/ChaCha20 或有界熵接口，注意勿伪造固定常量）。
   - `fchownat` 需严格遵守下层 ext4 只读 `-EROFS`、空路径/`AT_EMPTY_PATH` 与 RAMFS 所有权/用户指针校验。完成后复跑定向 `abi-check` + `ltp-probe` 观察 `getpid01`/`getppid01` 是否进入本体或暴露 `/proc/sys/kernel/pid_max` / 共享结果区。
2. **评估 `basic` 剩余 7 项缺口与 LA 用户态主线**：`execve`（`221`）、`times`（`153`）、`mount`/`umount`（`40`/`39`）、`MAP_SHARED` 及 `loongarch64` 用户态/FPU/PCI 盘路径。

### 关键证据入口

完整归档 SHA256、中间失败尝试（`run.rvgrsda6`/`run.hY2PRtGj`/`run.tuggsBkm`）、命令、被测产物哈希与 6 项 LTP 三阶段对照表见 `docs/stages/2026-11-23-abi-compat.md`（前序见 `docs/stages/2026-11-22-fp-context.md`）：

- `docs/design/abi-compat.md`、`docs/stages/2026-11-23-abi-compat.md`：本阶段完整设计依据、纠偏说明与验算表。
- `logs/remote/run.CLVMSN8o/`：归档 `6c5f72d77c6e22e68c659012d10689b24eb327622e382ffeab4bf4d64635b1ac`，`abi-check` 全套（含 `logs/abi-probe.b4KIxt4w/`）。
- `logs/remote/run.UAh9cp91/`：同归档 SHA，`persistent-check`（含 27 项 Python 回归、`contest,writable-root` Clippy、`logs/persistent-probe.UTKWk5Bm/`）。
- `logs/remote/run.rLFWu9JD/`：同归档 SHA，`smoke`（46+2 XFAIL、`release`+`debug` `user-probe`、`trap-nested`、`check-elf.py`）。
- `logs/remote/run.587c3586/`：归档 `2c38ca11dea89030b041c1cfaf14f5eea773f84c05397fa6fffebf2a148a75f8`，`ltp-probe`（`logs/ltp-probe.kKm59nux/{summary.json,inputs.sha256,case-*.serial.log}`；`kernel-rv.probe` SHA `0e6a19d4f2200d32514c585e6876ce44b7689ad15b10c46fa229eb6d6d008e41`）。
- `logs/remote/run.88259493/`：归档 `00ce3241a2fe8b07f9d0d12ace2d2f5d1a8ba92fe787d56df812288d4bc4bc15`，`platform-probe`＋`logs/platform-probe.gVndORFl/adjudication-0b059318/summary.json`（RV 两组各 25/6/1）。
- 五轮最终默认 `contest` 二进制完全一致：`kernel-rv` `b5b8b32f8a03ba5503960557d08b46a71568327a83e3c9fdaa4c74a10d0dd117`、`kernel-la` `d30f428273dbf13c812326a2289310b31ba28bb7987e02b2641c8217d51ea303`。
- 历史与保留失败：`run.1gw98bMh`、`run.83675648`、`run.rvgrsda6`、`run.hY2PRtGj`、`run.tuggsBkm`；更早 `run.UALpfQw1`、`run.5BoagOGv`、`run.364395ce`、`run.e0228781`、`run.8e0812a9`、`run.abe9eb04`。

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
