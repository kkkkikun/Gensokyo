# `Process` / `Thread` 显式拆分与 `CLONE_THREAD` 内核线程基础

## 设计目标与边界

Phase 2a（对应 [roadmap.md](../roadmap.md) Phase 2 第一阶段）将原先单体 `Task` 结构中“进程共享资源”与“线程私有执行现场”显式解耦为 `Process`（TGID、地址空间、FD 表、`SignalState` 动作与进程级未决信号、`nofile`、`umask`、父子关系、进程级 CPU/`rusage`）与 `Thread`（TID、用户上下文、独立信号掩码与线程未决信号、栈、`clear_tid`/`robust_list`、`cpu_time`、阻塞/就绪/Poll/Sleep 状态），为 `CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD` 的同地址空间多线程提供通用 Linux ABI 基础，同时保持 `smp=1` 单核协作调度与非零静态预算边界（`MAX_LIVE_PROCESSES = 64`、`MAX_LIVE_THREADS = 128`）。

## 关键不变量

1. **ID 命名空间统一性**：[task/mod.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/task/mod.rs) 在同一 `TaskTable` 上共享 PID/TID 分配空间（`MAX_LIVE_THREADS = 64` 增量线程槽，加上 `64` 个进程/主线程槽），主线程保持 `tid == tgid`，次级线程持独立 `tid != tgid` 且 `thread_group(tid) == Some(tgid)`。
2. **双架构 TLS 寄存器与上下文**：
   - RISC-V 64：[arch/riscv64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/user.rs) `UserContext::set_tls` 写 `registers[4]`（`tp`/`x4`）；`clone(2)` 参数顺序为 `(flags, stack, ptid, tls, ctid)`。
   - LoongArch 64：[arch/loongarch64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.rs) `UserContext::set_tls` 写 `registers[2]`（`$tp`/`$r2`）；`clone(2)` 参数顺序为 `(flags, stack, ptid, ctid, tls)`。
   - `clone3(435)` 统一从第 8 个字段 `field(7)` 读取 `tls`，并以 `stack + stack_size` 作为新线程栈顶。
3. **借用隔离与唤醒顺序**：
   - `Family::spawn_thread`（[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）先校验 `stack != 0`、`flags`（允许合法线程旗标并拒绝 `CLONE_DETACHED` 在 `clone3` 的使用、仅对 `clone(2)` 兼容忽略 `CLONE_DETACHED`）、可读可写 `parent_tid`（先写后回滚）及可用线程槽，发布 `tid`、`child_tid`（当 `CLONE_CHILD_SETTID`）与可选 `tls`（`CLONE_SETTLS`）和子线程返回 `0`、父线程返回 `tid`。
   - 次级线程经 `SYS_EXIT (93)` 退出时触发 `UserEvent::ExitThread`，执行 `finish_thread_and_wake`：先在活跃进程地址空间上清理 `robust_list`（标记 `FUTEX_OWNER_DIED` 并通过 `wake_futex_address` 唤醒等待者），再向 `clear_tid` 写 `0` 并按物理地址执行 `futex_wake(..., 1)`，随后撤销 TID 与线程槽而不产生 `SIGCHLD` 或可等待僵尸；若为组内最后一个线程（`live_threads == 0`），则转入进程组级退出清理（`stop_process`）。
   - `SYS_EXIT_GROUP (94)`（或致命默认信号/`SIGKILL`/看门狗预算）调用 `stop_process` 一次性清空同进程所有 `Thread` 槽并回收全部次级 `tid`（保留主 `tgid` 给 `Zombie` 供父进程 `wait4`）。
4. **线程组语义与信号拆分**：
   - **线程私有**：`ThreadSignals`（`mask`、线程私有 `pending` 与 sender）、`ThreadState`（`robust_list` / `clear_tid`）、`UserContext`（含 `tp` 与 FP 状态）和 `own_cpu`（支持 `RUSAGE_THREAD`）。
   - **进程共享**：`SignalState` 的 `actions`（`SIG_IGN`/`SIG_DFL`/handler）及进程级未决信号；`rt_sigaction(..., SIG_IGN)` 同步调用所有同进程线程的 `ThreadSignals::discard_pending` 丢弃已排队的被忽略信号；`Family::kill` 仅在同进程全部存活线程均屏蔽该信号时保留被 `SIG_IGN` 信号（`queue_termination_with_blocked`）。
   - **`execve(2)` 替换**：成功加载新镜像前终止全部兄弟线程并归并为主 `tgid`，重置线程注册与新上下文，**保留**调用线程的信号掩码与未决信号（仅 `process.signals.exec_reset()` 将捕获 handler 复原为 `SIG_DFL`）。
   - **`fork()`**：线程在共享地址空间中调用非 `CLONE_THREAD` `fork`/`clone(SIGCHLD)` 时仅复制调用者上下文与信号掩码至新单线程子进程（`tid == pid`）。
   - **`tkill(130)` / `tgkill(131)`**：支持按 `tid` 与可选 `tgid` 过滤向单线程投递信号。

## 实测限制（为 Phase 2b 预留）

- 目前内核堆仍为固定 `2 MiB`（`libc-bench` 的 `b_malloc_thread_stress` / `glibc` 多线分配压力下可见 `refused heap requests: 548..950`）。
- 协作调度仍无抢占时间片，长计算型密集压力（`/musl/libc-bench` 跨过 5 项 `b_malloc_*` 后、`/glibc/libc-bench` 伴随 `unsupported=78 readlinkat`）在 `180 s` 预算超时；`glibc` 静态二进制启动所需 `readlinkat(78)` 与动态 `libctest` 支持保留为下一子阶段工作。
