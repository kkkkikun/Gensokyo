# 2026-11-26 官网评测复盘与 RV64 `itimer` 对齐（Phase 0）

## 1. `c7b28fc` 首轮完整官网评测结果

对应已推送提交：`c7b28fc7732666efb68df95b751bc5dc794d9cf3`（`feat(boot): run a verified LTP selection from the original contest disks`）。

- **平台成绩总览**（用户截图 `media_1795663755945_26c7bbb6.png`）：
  - **总分**：`448.410007155637`
  - **`basic`**：`glibc-la = 92`、`glibc-rv = 92`、`musl-la = 92`、`musl-rv = 92`（合计 `368`）
  - **`ltp`**：`glibc-la = 113`、`glibc-rv = 113`、`musl-la = 113`、`musl-rv = 113`（合计 `452`）
  - 四列小计各 `205.0`；其余套件（`busybox`/`cyclictest`/`iozone`/`iperf`/`libcbench`/`libctest`/`lmbench`/`lua`/`netperf`）均为 `0`/`0.0`（`glibc` `libctest` 为 `-`）。
- **两份官方串口日志核对**（未入 Git，存放在 `logs/officer/`）：
  - `logs/officer/Riscv输出 (2).txt`：SHA256 `324faea987f3bc5e9f3b83fea1c285c6d52aff56281226d1d3ba3ba9b4222a9a`（2603 行），单盘 `sdcard-rv.img`、VirtIO-MMIO、`boot ok (arch=riscv64)`、正常 `Gensokyo: shutdown`、0 PANIC/TRAP、`root namespace released ... balanced=true`；`82` 次执行（`66` `basic` + `16` `ltp`）全部 `frames` 平衡。
  - `logs/officer/LoongArch输出 (2).txt`：SHA256 `948e4321b1554dbbfe77900a629b417f21bf907e9df49e5eaa46ab618195a0d1`（2517 行），单盘 `sdcard-la.img`、VirtIO-PCI（`8388608` 扇区）、`boot ok (arch=loongarch64)`、正常 `Gensokyo: shutdown`、0 PANIC/TRAP、`root namespace released ... balanced=true`；`82` 次执行全部 `frames` 平衡且全部 **`unsupported syscalls count=0`**。
- **离线 `basic` checker 对账**：使用 `scripts/official-check.py` 对两份官方串口日志逐项离线核对，四组 `(arch, libc)` 均精确匹配平台 `92` 分（**`30/32` 全过、`92/97` 断言通过**）。仅 `mount`（`mount return: -2`、`Exited(-100)`、`--- Assert Fatal ! ---`）与 `umount`（`mount return: -2`、`0/5` 断言）失败，根因为单盘 QEMU 测试环境未挂载 `/dev/vda2`。
- **LTP 计分口径观察**：`8` 个代表性测例（`exit01`、`fdatasync01`、`futex_wait02`、`getpid01`、`getppid01`、`poll01`、`preadv201`、`pselect02`）× 2 libc × 2 架构 = `32/32` 全部 `exited=0`、`0` 条 `TFAIL`/`TBROK`/`TCONF`。其中 `6` 个输出 `Summary: passed N` 的新 API 测例之和为 `1 + 100 + 1 + 2 + 6 + 3 = 113`（精确匹配平台 `ltp = 113`），而 `2` 个仅输出单行 `TPASS`、不含 `Summary:` 块的旧 API 测例（`exit01` 1 + `fdatasync01` 1）未被平台 LTP 计分器计入（日志 `TPASS` 合计 `115` vs 平台 `113`）。后续扩展 `boot-plan*.conf` 时需优先纳入包含 `Summary: passed` 的新 API 用例。
- **双架构未支持调用差异**：`LoongArch输出 (2).txt` 全程 `unsupported syscalls count=0`，而 `Riscv输出 (2).txt` 在上述 `6` 个新 API LTP 测例 × 2 libc（共 `12` 次运行）上均出现 `unsupported syscalls count=2 first=103 last=103`（`103 = __NR_setitimer`），原因为单次 `ITIMER_REAL` 在前序阶段仅对 `loongarch64` 开放。

---

## 2. Phase 0 未提交改动：RV64 `itimer` (`102`/`103`) 对齐与 `check-disk-suite` 修正

**代码状态**：工作区相对于 `HEAD = c7b28fc7732666efb68df95b751bc5dc794d9cf3` 为**未提交**改动（暂存区空，无 `git commit` / `git push`）。

### 2.1 RV64 单次 `ITIMER_REAL` 对齐

- [watchdog.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/watchdog.rs)：新增 `ALARM_DEADLINE` 与 `CURRENT_FATAL_ALARM`、`can_schedule_alarm()`、`next_interrupt()`、`publish_alarm(earliest, current_fatal)`（通过 SBI `TIME` `EID=0x54494d45`/`FID=0` 仅调整下一次绝对截止值 `budget.min(alarm)`）、`current_fatal_alarm_due()`、`TimerInterrupt::{BudgetExpired, PollAlarms, Continue}`，并在 `arm()` 与 `Budget::drop()` 清理 alarm 状态。
- [trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/trap.rs)：
  - `scause.Interrupt=1/code=5` 分支按 `TimerInterrupt` 分流：仅在 `BudgetExpired(outcome)` 打印 `watchdog trap stack:` 并终止；`PollAlarms` 原样经 `record_yield(frame.to_user_context())` 交还进程族调度循环扫描到期任务（不污染 `watchdog trap stack:`）；`Continue` 直接 `RESUME`。
  - `SyscallOutcome::Return(value)` 在推进 `frame.sepc += 4` 并写回 `a0` 后检查 `current_fatal_alarm_due()`，避免从内核睡眠/阻塞返回后再泄漏执行一条用户指令。
- [time.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/time.rs)：`wait_until()` 协同检查 `super::watchdog::expired().is_some() || super::watchdog::current_fatal_alarm_due()`。
- 跨架构门禁放开：将 [main.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/main.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 中 8 处 `#[cfg(all(target_arch = "loongarch64", feature = "disk-suite"))]` 统一放宽为 `#[cfg(feature = "disk-suite")]`，并更新 [itimer.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/itimer.rs) 与 [la64-itimer.md](file:///w:/home/kikun/Competition/core/Gensokyo/docs/design/la64-itimer.md)。
- **双架构探测扩展**：[la64-itimer.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/la64-itimer.c) 增加 `#if defined(__riscv)` `ecall` 分支；[la-itimer-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/la-itimer-probe.sh) 串行编测 `riscv64` 与 `loongarch64`（`control`/`spin`/`sleep`/`blocked`/`caught` 五模式各 5 个 ELF），验证 `control` `exited=0`、四类到期 `Signaled(14)`、`unsupported syscalls count=0`、`watchdog trap stack:` 零误报、`frames`/`heap` 守恒及 `sie-after=0`/`ecfg-after=0` 硬件恢复。

### 2.2 中间失败与前置 `check-disk-suite.py` 修正

- 保留中间失败快照 **`run.0YjDqlWT`**（`watchdog-check`）：`make check`（310 宿主）、3 组 `disk-suite` Clippy、RV64 `spinning`/`zero-sp`（`watchdog interrupt: code=5` ＋ `watchdog trap stack:`）、`long-sleep`（`timed-out deadline=155204668 observed=155204677`、`context resumptions: 0`）与全部 6 项 adapted `basic` 原 checker 均正常通过，唯独在 [check-disk-suite.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-disk-suite.py#L48) 断言 `text.count("Gensokyo: watchdog syscall boundary: ") == 1` 时失败（实测 `0`）。
- **根因（基线 `c7b28fc` 前置既定事实，非本次改动引入）**：`SYS_NANOSLEEP` (`101`) 已在前序 `caught-sigint` 阶段于 `kernel/src/syscall.rs:382` 接入进程族 `SyscallOutcome::Thread` 协作成睡（`State::ClockSleeping`），因此 `long-sleep` 在 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs#L1223) 的内核循环头检查预算超时并返回，不再经由 `trap.rs` 打印 `watchdog syscall boundary:`。
- **修正**：更新 [check-disk-suite.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-disk-suite.py#L48-L54)，显式切片检查 `/musl/basic/long-sleep` 无 U 态定时器中断与 `watchdog trap stack:` 且 `context resumptions: 0`。

---

## 3. 同一冻结快照串行验证结果

- **环境**：固定容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`Restored vendor inputs: 0`，基线 `c7b28fc7732666efb68df95b751bc5dc794d9cf3`（`Worktree dirty: true`）。
- **最终冻结源码归档 SHA256**：`eabce8821f62b8f7a9992387161065180227d337e5c3553971e258e315e1f94f`（仅以下 3 次串行最终通过运行共用同一归档）：
  1. **`run.Vlzlv44J`**（`bash scripts/remote.sh watchdog-check`，`Status: 0`）：`cargo fmt --check`、`310` 宿主单测、RV64/LA64 `disk-suite` 与 RV64 `disk-suite,user-probe` Clippy、`disk-suite.sh`（RV64 `spinning`/`zero-sp` 真实 `code=5` 与 `watchdog trap stack:`、`long-sleep` 协作超时、`rejected`/`faulted`、6 项 adapted `basic` 原 checker、无盘/坏盘负例）、`regression.py --group core`（6/6）、RV64 `probe-user.sh`（3×12 + `trap-nested`）与 `make all` 全通过。
  2. **`run.b6bnupdM`**（`bash scripts/remote.sh proc-stat-check`，`Status: 0`）：`310` 宿主单测、4 组 Clippy、RV64/LA64 `proc-stat-probe`、`wait-rusage-probe`、`exec-probe`、`abi-probe` 与 `make all` 全通过。
  3. **`run.LfG4FYZR`**（`bash scripts/remote.sh la-itimer-check`，`Status: 0`）：`310` 宿主单测、RV64 `contest` 与 LA64 `contest,syscall-audit-detail` Clippy、双架构 `la-itimer-probe.sh`（`riscv64` 与 `loongarch64` 各 5 模式全通过、`unsupported=0`、`sie-after=0`/`ecfg-after=0`、帧/堆守恒）、`la-fp-probe.sh` 与 `make all` 全通过。（注：修正 `check-disk-suite.py` 前的同内核 `la-itimer-check` 运行 `run.ma0mdHHa` 亦以 `Status: 0` 通过且默认内核 SHA256 一致。）
- **产物一致性**：上述三次冻结运行恢复的默认 `contest` 内核产物逐字节一致：
  - `kernel-rv` SHA256: `1221a3b146df045c0b0e1fa9417f822d010a9f658ce228d808c117e7a8556da9`
  - `kernel-la` SHA256: `e5a8562fb6f82fbcadc272488bb654005d1c3ecb7b9b957478936541870393f6`
- **本地回归**：`python3 -m py_compile scripts/check-disk-suite.py`、`bash -n scripts/la-itimer-probe.sh`、`python3 -m unittest discover -s tests/regression -v`（29/29 OK）。
- **未执行项**：本地无 `official-rv.img.xz` 缓存，按不重复下载镜像原则跳过 RV64 `ltp-probe`；RV64 实际原盘 LTP `103` 清零将于后续双架构候选评测或本地有盘复测时核验。
- **已知限制**：`ITIMER_VIRTUAL`/`ITIMER_PROF` 与周期 `it_interval` 仍返回 `-EOPNOTSUPP` (`-95`)；`SIGALRM` 用户捕获处理函数尚未接入信号帧投递（保持 `pending`，恢复默认/忽略后按 `SIG_DFL`/`SIG_IGN` 处理）。

---

## 4. Conventional Commits 草案（未暂存、未提交）

建议后续按两个边界拆分（需用户明确授权后方可 `git add` / `git commit`）：

1. `feat(riscv64): align one-shot ITIMER_REAL with loongarch64`
   - 覆盖 `kernel/src/arch/riscv64/{watchdog,trap,time}.rs`、`kernel/src/{main,syscall,process,itimer}.rs`、`tests/user/la64-itimer.c`、`scripts/la-itimer-probe.sh`；验证引述 `run.LfG4FYZR` 与 `run.b6bnupdM`。
2. `test(watchdog): verify cooperative nanosleep timeout in disk-suite checker`
   - 覆盖 `scripts/check-disk-suite.py`；说明前置 `c7b28fc` 协作 `SYS_NANOSLEEP` 行为与 `run.0YjDqlWT` → `run.Vlzlv44J` 验证。
3. `docs(stage): record c7b28fc official baseline, Phase 0 roadmap and RV64 itimer alignment`
   - 覆盖 `docs/stages/2026-11-26-official-eval.md`、`docs/{design/la64-itimer,design,debug-log,documentation,roadmap,ai-usage,handoff}.md`。
