# 双架构时间片抢占调度、`SYS_MADVISE (233)` 与超时现场诊断

## 设计目标与边界

Phase 2c（对应 [roadmap.md](../roadmap.md) Phase 2 第三阶段）在保持单核非抢占式内核（`smp = 1`，S 态 `SIE=0` / PLV0 `CRMD.IE=0`）安全模型不变的前提下，推进三项机制并建立 `libctest` 官方原盘基线：
1. **双架构用户态时间片抢占与阻塞唤醒定时器**：复用既有单拥有者看门狗闹钟通路 `watchdog::publish_alarm`（RV64 SBI `TIME` / LA64 核定时器 `CSR_TCFG`），在多就绪线程并存或存在定时阻塞线程时自动安排唤醒/抢占点，无需内核态锁或中断抢占。
2. **`SYS_MADVISE (233)` 真实语义**：为全常驻私有匿名页实现 `MADV_DONTNEED` 按页清零（消除 RV64 `/musl/libc-bench` 的 `158` 次 `233` 未支持调用），同时保留对齐与完整区间映射校验。
3. **`syscall-audit-detail` 超时现场诊断**：在测试超时退出时输出全活线程 `tid`、`tgid`、阻塞/就绪状态、`pc` 与 `sp`，直接锁定后续阻塞点。

## 关键不变量

1. **单核用户态抢占不破坏内核借用安全**：
   - [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 在 `Family::run()` 切换进用户态前（`#[cfg(feature = "disk-suite")]`），将 `earliest` 计算为三路最小值：`real_timer` 闹钟截止点、所有线程定时阻塞截止点（`ClockSleeping` / `FutexWaiting { deadline: Some(..) }` / `Polling { timeout: Some(..) }`），以及当 `ready_count > 1` 时的 `10 ms` 时间片截止点（`ticks() + (freq / 100).max(1)`：RV64 `100_000` ticks @ `10 MHz`，LA64 `1_000_000` ticks @ `100 MHz`）。
   - `current_fatal` 严格仅来自 `ITIMER_REAL`，因此时间片到期经 `watchdog::timer_interrupt()` 返回 `TimerInterrupt::PollAlarms` 后，只通过 `UserEvent::Yielded(context)` 让出用户时间片并重排 `cursor` 轮转调度，绝不触发系统调用边界误杀或冗余串口日志；单线程且无定时等待时 `earliest = None`，零额外定时器开销。
2. **`SYS_MADVISE (233)` 全有或全无区间语义**：
   - [syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 将 `SYS_MADVISE (233)` 路由至 `SyscallOutcome::Memory`；[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 校验 `<asm-generic/mman-common.h>` 建议码（`0|1|2|3|8|14..=17` 非破坏性校验，`4` 即 `MADV_DONTNEED`，其余返回 `-EINVAL`）。
   - [mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs) 在 `UserPage` 增加 `anonymous: bool`（仅私密匿名 `mmap`、`UserHeap` 与 `grow_stack_page` 置 `true`；ELF/共享匿名/文件映射与 `signal_restorer` 保持 `false` 并跨 `fork` 原样继承）；[mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) `madvise_range` 先以 `O(log P)` 二分全量校验页对齐及区间每一页均有 `owned_page`，任一缺页即提前返回 `Err(UserError::NotMapped)`（`-ENOMEM`）而不部分修改前导页，确认全映射且 `dontneed == true` 时仅清零 `page.anonymous && !page.beyond_eof && signal_restorer != Some(va)` 的 `UserFrame::Private` 物理页。
3. **仅审计特性开启超时线程诊断**：
   - `Family::report_timeout_threads` 置于 `#[cfg(all(feature = "disk-suite", feature = "syscall-audit-detail"))]`, 在循环头超时与 `UserEvent::Stopped(TimedOut)` 两处出口统一打印各线程 `tid`/`tgid`/`state`/`pc`/`sp`，默认 `contest` 构建完全静默。

## 实测结果与定位出的 Phase 2d 焦点

- **双架构 `/musl/libc-bench` 清零零缺口通关**：RV64 与 LA64 均以 `Exited(0)` 完成全 27 项且 **`unsupported syscalls count=0`**。
- **精准锁定 `/glibc/libc-bench` 停滞点**：`timeout thread` 诊断证实 `tid=9` 处于 `futex`、`tid=10` 与 `tid=11` 处于 `ready` 并反复停在 `mmap` 失败返回分支（RV64 `pc=0x38bfe`、`sp=0x3000fa10`/`0x34021ad0`；LA64 `pc=0x120039fb8`），结合只读反汇编指向 glibc 多线 `arena.c` (`new_heap` / `aligned_heap_area`) `64 MiB`/`128 MiB` `mmap` 尺寸超限重试。
- **锁定 `/musl/libctest_testcode.sh` 入口原因**：[libctest-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/libctest-probe.sh) 首轮观测到原盘 `/musl/run-static.sh` 与 `/musl/run-dynamic.sh` 不带 `#!` shebang（无 `#!` 时 `execve` 返回 `-ENOEXEC`，且 `musl.plan` 未绑定 `/bin/sh -> /musl/busybox`），导致脚本未真正进入 `./runtest.exe`。
