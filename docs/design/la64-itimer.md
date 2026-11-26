# RV64 / LA64 有界单次 ITIMER_REAL

LA 的 musl/glibc getpid01 和 getppid01 各出现 `[103,103,227]` 未支持序列，随后 `c7b28fc` 首轮官网评测中也观察到 RV64 上 6 项新 API LTP（×2 libc = 12 次）出现 `[103, 103]`（`__NR_setitimer`）。诊断输入实际为 ITIMER_REAL、interval=0、第一次 value=30秒、第二次 value=0，两次都取 old。原 LTP 框架 `fork_testrun` 在 fork/wait 外调用 `alarm(timeout)` 和 `alarm(0)`。

## 请求和寿命

RV64 与 LA64 `disk-suite` 下的 102/103 均通过现有 ThreadRequest 送到已恢复内核根的 Family。每任务只持有一个可选稳定计数器截止值。按照原始 64 位 itimerval 布局读取两组有符号 sec/usec，单位和溢出均验证，向上换算 ticks，value=0 或 Linux 兼容的空新值表示取消。old/value 同址安全，先完整复制输入。旧值地址无效时按 Linux 在更新后返回 EFAULT。getitimer 返回剩余值，查询调用不改变计时。fork 子任务的计时器为空，exec 保留同一 Task 中的计时器，停止和家族释放不留状态。

## 计时与信号

双架构分别由 `arch/riscv64/watchdog.rs`（SBI `TIME` `EID=0x54494d45/FID=0`）与 `arch/loongarch64/watchdog.rs`（核心定时器 `TCFG`/`TICLR`/`ECFG.TI`）的 watchdog 拥有物理定时器，家庭执行预算和任务 alarm 分存。调度前发布任务中最早截止值，硬件只设定两者的较早值。中断处理后若是 supervisor budget 到期，沿原终止路径（并记录 `watchdog trap stack:`）。若是任务 alarm 到期（`PollAlarms`），从 trap 帧原样交还上下文而不推进 PC 或改返回寄存器（亦不打印伪预算超时 stack 日志）。在内核根扫描到期任务，清除其单次截止值并产生真实 SIGALRM。默认且未屏蔽时按 Signaled(14) 结束任务，屏蔽时保持 pending，忽略时弃置。无用户态执行时，family 循环的计时检查仍能处理到期。已运行的默认致命 alarm 能中断当前任务内核态的 nanosleep 忙等（`wait_until` 与系统调用返回边界协同检查 `current_fatal_alarm_due()`）。结束时清除发布字段及原硬件状态，不改变既有单 hart、S/PLV0 非抢占、IRQ 与 FP 上下文安全约定。

范围限于有 supervisor 硬件 guard 的双架构家族单次 ITIMER_REAL。周期、CPU timers 和脱离 owner 的正值 arming 返回 EOPNOTSUPP。SIGALRM 用户信号帧仍未实现，注册的捕获 alarm 只会保持 pending，无法运行用户 handler。采用同现有兼容方案，在改为默认或忽略时才处理已有 pending。原 LTP 使用的 30秒超时在 5秒 supervisor 预算之后，正常运行会先取消。双架构原创 probes（`tests/user/la64-itimer.c` + `scripts/la-itimer-probe.sh`）已实际验证 RV64/LA64 25ms 自旋抢占、短/长睡眠、blocked 和 caught pending，且 `watchdog-check` 验证原 RV64 watchdog 仍能真实超时。

## 诊断

所有 ELF 审计保留第一/最后/总次数，并最多记录前16个未知调用编号。构建特性 `syscall-audit-detail` 可选记录尚未支持的 103 请求的签名、old 地址是否存在及读取后的两个时间对，不保存地址或用户指针。状态只在受控用户跑测期间有效，在用户输出结束后打印。被测 ELF 和运行库均未修改。
