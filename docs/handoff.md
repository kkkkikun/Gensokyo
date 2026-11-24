# 实时交接记录（Gensokyo）

更新时间：2026-11-23，Codex接手复审ELF生命周期阶段后，正在完成getrandom阶段。random-check已通过，十项原getrandom观察8项TPASS/exit0、04两libc仍NOFILE限制TBROK。当前run.ad99915c（核心六项LTP，exec session49763）待收齐；不要重复启动。下列原ELF生命周期内容暂作前序记录，最终收口后更新当前检查点。

## 当前仓库与工作树状态

- 分支与 `HEAD`：`main` @ `0b3a76ab3c44ed50772bc764e69a880fef6eaae8`（工作树 dirty，暂存区为空；未执行 `git add`、`git commit`、`git push` 或任何历史改写）。
- 全部历史阶段修改（含 Codex 先前的 `ownership-fd` / `shared-vm` / `job-control` 与本轮 `elf-lifetime`）及全部失败/通过日志均保留在本地工作树；**切勿 clone 覆盖，切勿 reset/stash/clean**。
- 在途进程或远程任务：**无**。

## 固定验证环境与约束

- 固定容器镜像：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`（8 CPU / 16 GiB / 离线 / 非特权，`nightly-2025-05-20`，QEMU 10.0.2）。
- 服务器任务必须串行运行（共用远端目标缓存，禁止并发触发两个远端运行）；官方资产输入固定复用经 SHA 校验的 `run.adadeec1`。
- 从 Windows / PowerShell 调用 `scripts/remote-native.ps1` 时需传入 WSL UNC 路径参数 `-ProjectPath \\wsl.localhost\Ubuntu-22.04\home\kikun\Competition\core\Gensokyo`。
- **禁止行为**：不直接调大 `2 MiB` 内核堆常数掩盖内存持有缺陷；不按测例名做特例绕过；不使用 MiniMax 或旧 AgentHub；未经明确授权不提交、不推送、不提交平台评测。

## 本阶段完成内容（`elf-lifetime`，Antigravity）

1. **Stage A：实证区分 `fork() ENOMEM` 来源（`run.dbecaa2c`）**
   - 在 [kernel/src/mm/paging.rs](../../kernel/src/mm/paging.rs)、[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs) 与 [kernel/src/file.rs](../../kernel/src/file.rs) 将页表堆元数据分配失败独立为 `PageError::OutOfMemory`（区别于物理页框不足 `PageError::NoFrames`），并提供 `UserAddressSpace::pool_free_frames()`。
   - 在 [kernel/src/mm/heap.rs](../../kernel/src/mm/heap.rs) 与 [kernel/src/heap.rs](../../kernel/src/heap.rs) 增加 `min_free` 水位线、`Heap::peak_used` 与 `Heap::reset_peak`（保持 `HeapStats` 结构兼容）；在 [kernel/src/process.rs](../../kernel/src/process.rs) 增加 copy-only 的 `ForkFailKind` / `ForkFailures`，记录 `signal`、`files`、`data-frames`、`table-frames`、`vm-metadata`、`table-metadata`、`capacity`、`tid-fault` 及失败瞬间堆/页框快照。
   - 实测快照 `run.dbecaa2c`（`logs/ltp-probe.SusGZV8g/case-01.serial.log`）证实 `musl/getpid01` 唯一报错源为 `vm-metadata=1`（`fail-frames=260408`、`fail-free=19936`、`fail-largest=12432`、`before-family-free=334448`、`peak-used=2091504`），而非物理内存或 FD/signal 配额耗尽。
2. **Stage B：主 ELF 与解释器缓冲按值所有权收口（`user_elf` / `disk_elf`）**
   - 将 `user_elf::run_bytes` 改为按值接收 `bytes: Vec<u8>`，在 [kernel/src/user_elf.rs](../../kernel/src/user_elf.rs)（`prepare_image` / `run_image` / `PreparedImage`）与 [kernel/src/disk_elf.rs](../../kernel/src/disk_elf.rs) 中确保主 ELF 段映射完成后立即 `drop(bytes)`，再读入 `PT_INTERP` 动态解释器；解释器 `(image, parsed)` 限定于内部作用域并在映射完成后即行释放；全部验证与释放完成后方才打印 `the image is valid`、构造栈、`drop(program)` 并移交 `process::run`。
   - 新增大型 ELF 并发 fork 反例 [tests/user/elf-lifetime.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/elf-lifetime.c)（`953896 B` ELF，在 `pipe2` 栅栏下并发保持 36 个子进程并回收），并同步升级 [scripts/abi-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/abi-probe.sh) 与 [scripts/check-abi-probe.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-abi-probe.py)（校验 `before-family-free > 1,900,000`、`peaks[1] < 1,400,000`、`elf_lifetime` 0 次 fork 失败及 `abi_compat` 原有 `tid-fault=1`）。
3. **文档与设计记录同步**：新增 [design/elf-lifetime.md](file:///w:/home/kikun/Competition/core/Gensokyo/docs/design/elf-lifetime.md) 与 [stages/2026-11-23-elf-lifetime.md](file:///w:/home/kikun/Competition/core/Gensokyo/docs/stages/2026-11-23-elf-lifetime.md)，并更新 `docs/{design,debug-log,ai-usage,references,documentation,roadmap,ltp-plan}.md` 及 `README.md`（保留前序 Codex 与历史记录；前一步细节仍见 [stages/2026-11-23-job-control.md](file:///w:/home/kikun/Competition/core/Gensokyo/docs/stages/2026-11-23-job-control.md)）。

## 最终同态验证矩阵与二进制指纹

以下六个运行均验证了最终同一套源码，经 `sha256sum` 确认默认产物逐字节一致：
- 默认 `kernel-rv` SHA256：`d01a7b2bfd61b89577da53732e2b93f8850a903d8c699d5667683cd33bbee6e4`
- 默认 `kernel-la` SHA256：`72760cc7e878cd2bd36c25b0b98d884a812d9b8e5cf230b1e6e3cfc08075b4d8`

| 检查入口 | Run ID / Archive SHA256 | 核心实证结果 |
| --- | --- | --- |
| `bash scripts/remote.sh abi-check` | `run.BXyROK3s` / `c6c17225...7a573d` | **Status 0**：`fmt` + `266` 宿主单测 + 默认/`contest` 双 Clippy + `elf_lifetime`（`953896 B`, 36 子进程, `before-family-free=2073056`, `peak-used=1075824`）& `abi_compat` + `pipe`/`metadata`/`fd`/`fp`/`process` 探针 + `make all` |
| `bash scripts/remote.sh elf-chain` | `run.kFbpuZ8A` / `c6c17225...7a573d` | **Status 0**：`contest` RV Clippy + `elf-chain-probe.sh`（PIC 解释器与 `missing_interp` 错误清理）+ `make all` |
| `bash scripts/remote.sh job-check` | `run.Yi3oFlh7` / `c6c17225...7a573d` | **Status 0**：`fmt` + `266` 宿主单测 + 默认/`contest` 双 Clippy + `job`/`process`/`shared`/`abi`/`fp` 探针 + `make all` |
| `bash scripts/remote.sh smoke` | `run.mrsb8Lju` / `c6c17225...7a573d` | **Status 0**：QEMU 46 passed + 2 已知 `loongarch64/paging-noexec` XFAIL，RV `user-probe` 2 passed，`nested-trap` 1 passed，ELF 检查与 `contest` RV/LA 构建 |
| `remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1` | `run.f3886909` / `198f3307...9724cc` | **Status 0**：`subset.img` SHA 不变，`integrity_problems: []`；**六项原 LTP ELF（musl+glibc `exit01`/`getpid01`/`getppid01`）全部 `exited=0` 且主体 `TPASS`**（`musl/getpid01` 峰值 `956480`、`children=101 reaped=102`、0 fork 失败、`unsupported=[3, 103, 227]`）；`ltp_verdict=not_adjudicated`、`ltp_pass_count=null`、`platform_score_confirmed=false` |
| `remote-native.ps1 -Task platform-probe -AssetRun run.adadeec1` | `run.d5102f17` / `ba063d06...1424d` | **Status 0**：`official-rv.img` SHA 不变，`balanced=true`，`{"exited_zero_unjudged": 62, "failed_exit": 4}`；`adjudicate-platform-basic.py` 匹配 `pre-20250615`（`4b40ee92`）判定（`adjudication-abf90a3e`）保持 **musl 28/4、glibc 28/4**（`execve`/`mount`/`times`/`umount`）无回退 |
| 本地 Python 回归单测 | `tests/regression` | `Ran 27 tests in 0.480s` `OK` |

本阶段中间失败留痕（完整保存于 `logs/remote/`，不删改）：`run.tH0g6dS6`（`rustfmt` Status 2）、`run.Mkjxwsg0`（重构编译 Status 101）、`run.1iaaQ5lg`（Clippy Status 101）、`run.repru2bc`（`check-abi-probe.py` 未放行 `abi_compat` `tid-fault=1` Status 1，时 `elf_lifetime` 已过）。

## 当前已知边界与下一步建议

1. **原 `basic` 盘剩余 4 项（每组 28/32 之外）**：`execve`（221）、`mount`/`umount`（40）、`times`（153），其中 `execve` 同时也是后续扩展复杂用户测例和 shell 链路的关键能力；也可扩展下一批原始 LTP 用例以观察 `103`（`setitimer`）、`227`、`278`（`getrandom`）等真实阻塞点。
2. **源码小提醒**：`kernel/src/user_probe.rs:693` 在 `--features user-probe` 下有一条 pre-existing `unused_mut` 警告；本阶段未改动该文件，若后续修改 `user_probe.rs` 可顺手去除。
3. **架构缺口**：LoongArch 64 用户态/PCI/FPU、`CLONE_VM`/线程、完整信号递送尚未实现，`loongarch64/paging-noexec` 保持已知 QEMU PNX XFAIL。

---

## 给 Codex 的接续提示词

```text
在同一工作目录 /home/kikun/Competition/core/Gensokyo 接手。先阅读 AGENTS.md、docs/handoff.md 和 docs/stages/2026-11-23-elf-lifetime.md，再核对当前 HEAD（0b3a76ab3c44ed50772bc764e69a880fef6eaae8）、git status -s、实际 diff 及相关日志证据；不要只 clone 远程，不要 reset/stash/clean，未经明确范围授权不暂存、commit、push 或提交平台。

前序已完成：通过 PageError::OutOfMemory / Heap::peak_used / ForkFailures 实证定位 musl/getpid01 的 fork ENOMEM 源自 vm-metadata=1（run.dbecaa2c），并将 user_elf/disk_elf 主 ELF 与 PT_INTERP 解释器缓冲改在映射后、进 Family::run 前释放，新增 elf-lifetime 并发 36 子进程反例。最终同态树已通过 abi-check（run.BXyROK3s）、elf-chain（run.kFbpuZ8A）、job-check（run.Yi3oFlh7）、smoke（run.mrsb8Lju）、六项原 LTP 全部 exit0/主体 TPASS（run.f3886909，非正式裁定，musl/getpid01 unsupported=[3, 103, 227]）以及原始 basic 盘离线 checker 判定两组各 28/32（run.d5102f17，adjudication-abf90a3e，仅 execve/mount/times/umount 仍失败）。当前无在途后台或远程任务。

下一阶段请根据实测缺口优先确定并推进下一聚焦机制（例如：扩展更多原始 LTP 测例以实证探测下一个真实阻塞调用如 setitimer/getrandom/signal 等，或围绕 execve 等补齐 basic 剩余 4 项 / 后续 RISC-V 功能），同样先审查设计、生命周期与安全/资源回收不变量，再实现、编写自有正反例并串行使用既有服务器测试入口验证；同步维护 docs/design/*、docs/stages/*、docs/debug-log.md、docs/ai-usage.md、docs/references.md 与 docs/handoff.md，不把小批 LTP/basic 观察宣称为官网分数。
```
