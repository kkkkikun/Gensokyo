# RISC-V 用户浮点现场阶段与 LTP 再观测

2026-11-22。针对上一阶段（[pipes 与早期 LTP 启动](2026-11-22-pipes.md)）中 6 个原始 LTP ELF 在 `sstatus.FS=Off` 下触发 `cause=2` 非法指令（`c.fsdsp`/`c.fsd`）的问题，本阶段完成 RV64 用户浮点现场设计与实现、定向 FP/fork/隔离/故障/超时探针验证、完整 46/2 + debug/release `user-probe` + `trap-nested` + ELF 检查回归、同批 6 项原始 LTP 重跑，以及原盘 66 程序回归复核。设计细则见 [RV 用户浮点现场设计](../design/fp-context.md)。

## 源码快照与验证

所有服务器验证均基于 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的 dirty 未提交归档（未执行 `git commit`/`push`）。固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8 CPU / 16 GiB / 离线 / 非特权，`nightly-2025-05-20`，QEMU 10.0.2（RV 1 GiB / `smp=1`）。

| 快照 / 归档 SHA256 | 实际验证与结果 |
| --- | --- |
| `run.8e0812a9` / `run.abe9eb04` | 未到达服务器：`scripts/remote-native.ps1` 在非交互管道中调用 `ssh.exe -G` 时，OpenSSH 向 stderr 输出 `Pseudo-terminal will not be allocated...`，触发 PowerShell 5.1 `$ErrorActionPreference='Stop'` 下的 `NativeCommandError` 中止（`task=`、`fetch=1`、`overall=1`）。保留故障记录，随后在 `remote-native.ps1` 增加 `Invoke-Native`（保持 `$LASTEXITCODE != 0` 抛错）与 `-T`/`RequestTTY=no` 修正。 |
| `run.UALpfQw1` / `dfe1fe08830a33d36f42ceb8a04cfbd7a68298548122c678782c44ab80a7bbd7` | `bash scripts/remote.sh fp-check`：通过 `fmt --all --check`、254 项宿主测试、默认与 `contest` 双架构 Clippy（`-D warnings`）、`fp-probe.sh`、`process-probe.sh`、`resume-probe.sh`、`pipe-probe.sh`、`probe-user.sh`（`user-probe` release + `trap-nested` 帧大小 `560` 且内核态 `sstatus=0x200000100`）与默认 `make all`，`task=0`/`fetch=0`/`overall=0`。 |
| `run.5BoagOGv` / `dfe1fe08830a33d36f42ceb8a04cfbd7a68298548122c678782c44ab80a7bbd7` | `bash scripts/remote.sh smoke`（与 `run.UALpfQw1` 同归档 SHA）：46 项标准 QEMU 通过、2 项已知 `loongarch64/paging-noexec` 为 XFAIL（含双架构 `trap-illegal`/`trap-breakpoint` 验证 `.Lskip_fp_save`）、`check-elf.py` 校验 `kernel-rv` 保持软浮点 ABI 与独立 RX/RW 段、`user-probe`（release + `debug`）与 `trap-nested` 通过，`task=0`/`fetch=0`/`overall=0`。 |
| `run.364395ce` / `f99f3c407e2e2e412b02b2746fa7328e7d233d681fa65eb3f723f65709f226d2` | `scripts/remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1`（仅改 `remote-native.ps1`）：在记录的子集 ext4 与派生 `/lib` 下重跑同 6 个未改写原始 LTP ELF，`task=0`/`fetch=0`/`overall=0`，`subset.img` 前后 SHA 一致，`integrity_problems=[]`。具体行为推进见下表，不计 LTP 通过数。 |
| `run.e0228781` / `cc091955d25f0320133559d12c13218ca1d387233e4429394853bf24dc121ce2` | `scripts/remote-native.ps1 -Task platform-probe -AssetRun run.adadeec1`：原始盘 66 程序全量执行，58 `exited_zero_unjudged` / 6 `failed_exit` / 2 `faulted`，原盘 SHA `95973543...` 不变，`namespace` heap 平衡。本地使用 pinned tag `4b40ee92e8b594fb20e3957ebc2f79ad43aca538` checker 离线判分（`adjudication-70bc040b/summary.json`）：RV `musl` 与 `glibc` 两组仍各 **25 通过、6 失败、1 用户 fault**（`execve`/`getppid`/`mount`/`munmap`/`times`/`umount` 失败，`mmap` fault），无回归。 |

最终被测默认 `contest` 产物在 `run.UALpfQw1`、`run.5BoagOGv`、`run.364395ce`（恢复后重建）和 `run.e0228781` 中 SHA256 完全一致：
- `kernel-rv`：`1844f33230b00724304824e2e4898c0843214033eca2c9fbca0c9bfe8dcf315c`
- `kernel-la`：`9fd73c943d4fe522854ddfc432e3584eecb49577d2f749f2aa5f907677bdcf50`
- LTP probe 临时内核 `logs/ltp-probe.vTG3rSnm/kernel-rv.probe`：`ce3b50016d6a8df36b115a149dfef5cd388cca2662f660b2f0a422973f76c31c`（与默认产物分开，不混用）。
- WSL 本地 27 项 Python 回归测试（`tests/regression`）在本阶段脚本更新前后均全通过。

## 定向 FP 探针覆盖范围

`scripts/fp-probe.sh`（[check-fp-probe.py](../../scripts/check-fp-probe.py) 校验，`run.UALpfQw1/logs/fp-probe.UJ5BVFzX/`）在同一盘顺序执行 5 个独立 ELF：

1. `01_fp_dirty_fault`（[fp-dirty.S](../../tests/user/fp-dirty.S)）：向 `f0`–`f31` 写入 `0xdeadbeef00000000+i`、置 `fcsr=0x7f` 后触发页故障（`cause=15`）。
2. `02_fp_dirty_loop`：向 `f0`–`f31` 写入非零值并置 `fcsr=0x7f` 后进入 `fadd.d` 死循环直至 `watchdog` 到期 `TimedOut`。
3. `03_fp_state`（[fp-state.S](../../tests/user/fp-state.S)）：在故障与超时之后启动，入口第一条指令立即抓取初始 `f0`–`f31` 与 `fcsr` 并断言 33 个槽全为 0；随后三轮分别装入 NaN-boxing 32 位位型（`0xffffffffdead0000+i`，`fcsr=0x75`）、signaling NaN（`0x7ff0000000000001+i`，`fcsr=0x5a`）和带符号位模式（`0x80000000beef0000+i`，`fcsr=0x2f`），依次跨 `RESUME`（`getpid`）、`SP=0` `sched_yield` 与 `File`（`write`）事件后快照全部 99 个 64 位槽位输出纯 hex 载荷并逐位验证相等且无内核日志污染。
4. `04_fp_fork`（[fp-fork.c](../../tests/user/fp-fork.c) + [fp-helpers.S](../../tests/user/fp-helpers.S)，`-march=rv64gc -mabi=lp64d`）：`readelf -h` 确认 `Flags: 0x5, RVC, double-float ABI`，`objdump -d -M no-aliases` 确认包含 `c.fsdsp`/`c.fldsp`；测试 C `double`/`float` 跨 syscall 栈溢出保存、`frm` 舍入模式（`RDN` vs `RUP`）及 `fflags`（`NX`/`DZ`）、C `double` 经 `clone` 继承与隔离、纯汇编精确 32×FPR+`fcsr` 经 `clone` 继承、pipe 同步唤醒下父子互不污染与子进程脏 FPU 页故障隔离。
5. `05_fp_clean_after`（[fp-clean-after.S](../../tests/user/fp-clean-after.S)）：在 `fork` 探针结束后再次验证新程序入口首指令观测到 `f0`–`f31=0` 与 `fcsr=0`。

5 个程序全部满足 `frames_before == frames_after`、`live=0`、单程序 heap 前后相等且最终 `root namespace` heap 平衡。

## 首批 6 项 LTP 再观测结果

`run.364395ce/logs/ltp-probe.vTG3rSnm/`（与 `run.28c3c370` 相比，所有 6 项均已消除 `cause=2` 启动异常）：

| 原始 ELF | 上一轮（`run.28c3c370`） | 本轮实际观测（`run.364395ce`） |
| --- | --- | --- |
| `/musl/ltp/testcases/bin/exit01` | U 态启动 `cause=2`（`c.fsdsp`） | 完成 `fork`/`wait`（`children=1 reaped=2`），输出 `exit01 1 TPASS : exit() test PASSED`；因调用 36 次 syscall `135`（原误记为 `rt_sigaction`，2026-11-23 已纠偏实为 `rt_sigprocmask`）返回 `ENOSYS` 报 `TWARN`，以 `Exited(4)` 结束。 |
| `/musl/ltp/testcases/bin/getpid01` | U 态启动 `cause=2`（`c.fsdsp`） | 进入测试框架，`tst_memutils.c:91: TBROK: Failed to open FILE '/proc/meminfo' for reading: ENOENT (2)`，`Exited(2)`（`unsupported=2, first=123, last=29`）。 |
| `/musl/ltp/testcases/bin/getppid01` | U 态启动 `cause=2`（`c.fsdsp`） | 同上，`TBROK: Failed to open FILE '/proc/meminfo' for reading: ENOENT (2)`，`Exited(2)`（`unsupported=2, first=123, last=29`）。 |
| `/glibc/ltp/testcases/bin/exit01` | 解释器 `cause=2`（`c.fsd`） | 越过 `c.fsd` 并执行 17 次恢复（`unsupported=0`），停在 `error while loading shared libraries: libc.so.6: cannot stat shared object: Invalid argument`，`Exited(127)`。 |
| `/glibc/ltp/testcases/bin/getpid01` | 解释器 `cause=2`（`c.fsd`） | 同上，17 次恢复后 `cannot stat shared object: Invalid argument`，`Exited(127)`。 |
| `/glibc/ltp/testcases/bin/getppid01` | 解释器 `cause=2`（`c.fsd`） | 同上，17 次恢复后 `cannot stat shared object: Invalid argument`，`Exited(127)`。 |

结论边界：`ltp_verdict=not_adjudicated`，`ltp_pass_count=null`，没有新增平台分数或 LA 用户进展。下一阶段按上述真实观测推进阻塞根因（例如 glibc `libc.so.6` stat `EINVAL` 诊断、信号 `rt_sigaction`/基本 `/proc/meminfo` 或 `execve` 等，按需求取舍）。

## 拟拆分的 Conventional Commit 草案（未暂存/未提交）

```text
feat(riscv64): save and isolate user floating-point context

Enable sstatus.FS for RISC-V U-mode while keeping kernel Rust on the
integer-only riscv64imac target with S-mode FS=Off. Zero f0-f31 and fcsr
on fresh user entry and unwind, preserve all 32 64-bit FP registers and
fcsr across in-slice RESUME traps, kernel-root event resumptions, and
SIGCHLD forks, and skip FP instructions on S-mode kernel traps. Raise
RISCV64_TRAP_STACK to 16 KiB and update UserEvent size bounds.

Validation: 254 host tests, fmt, default/contest dual Clippy, fp-probe
(fault/timeout zero-init, 99-slot RESUME/SP=0 yield/File, RVC LP64D
C ABI/rounding/flags, fork inheritance and parent-child/fault isolation),
process/resume/pipe/user/nested probes, 46/2 smoke + release/debug
user-probe + check-elf, unchanged raw basic image (25/6/1 per RV group)
and 6-case LTP startup rerun advancing all 6 past FP faults.
No LA user/FPU, full signal/proc/exec, LTP pass count or platform score
claimed. Antigravity (Gemini 4 Hydrogen) reviewed, implemented, tested,
and documented.
```
