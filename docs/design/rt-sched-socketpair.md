# 实时优先级调度、内存锁与 `AF_UNIX` `socketpair`

2026-11-27（Phase 3c）。为支撑原盘 `cyclictest` 与 `hackbench`，在单核 `Family` 调度器接入真实按优先级选择，补齐 `sched_*`（`118`–`122`、`125`–`126`）、`mlock`/`munlock`/`mlockall`/`munlockall`（`228`–`231`）与 `AF_UNIX` `SOCK_STREAM` `socketpair(199)`。

## 调度与优先级不变量

- **每线程状态**：`Thread`（[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）持有 `sched_policy: i32`（默认 `SCHED_OTHER = 0`）与 `sched_priority: i32`（默认 `0`）。`SCHED_FIFO (1)` 与 `SCHED_RR (2)` 允许优先级 `1..=99`，`SCHED_OTHER (0)` / `SCHED_BATCH (3)` / `SCHED_IDLE (5)` 仅允许 `0`。
- **继承与重置**：`CLONE_THREAD` 继承调用线程的策略与优先级；`fork()` 若未置 `SCHED_RESET_ON_FORK (0x4000_0000)` 则继承，置位则将子进程重置为 `(SCHED_OTHER, 0)`。
- **真实优先级选择**：主调度循环先在所有 `State::Ready` 线程中求最大 `sched_priority`，再从 `cursor` 起在该最高优先级集合内轮转选择。当所有线程优先级均为 `0` 时完全退化为原有轮转顺序；当高优先级实时线程就绪（如 `clock_nanosleep` 到期唤醒）时立即抢先于普通优先级线程运行。
- **亲和性与内存锁**：`sched_setaffinity(122)` 校验单核 CPU 0 掩码非空（位 0 必须置位，否则 `-EINVAL`）；`mlock`/`munlock`/`mlockall`/`munlockall` 校验参数有效性与地址无溢出后返回 `0`（内核无交换区，所有常驻页均已锁定在物理内存中）。

## `AF_UNIX` `socketpair(199)`

- 在 [socket_io.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/socket_io.rs) 复用既有 `State::Connected` 双向流缓冲端点，创建一对互持 `Weak<RefCell<Socket>>` 对端的 `Target::Socket`，通过 `open_pair_limited` 原子分配两个 FD 并遵守 `NOFILE` 与 `SOCK_CLOEXEC` / `SOCK_NONBLOCK` 语义；写回用户 `sv[2]` 失败时回滚关闭两个 FD。
- 读写、对端关闭后先排空再 EOF、`EPIPE` 与 `poll`/`ppoll`/`pselect6` 均复用既有流式套接字路径。

## 已知边界

- 仅支持单核 CPU 0 亲和性；不支持 `SCHED_DEADLINE`、`setpriority`/`nice` 或 `AF_UNIX` 路径绑定/`SOCK_DGRAM`/`SCM_RIGHTS`。
- 当前 `Family` 进程槽上限为 `MAX_LIVE_PROCESSES = 64`，尚不足以容纳 `hackbench` 默认 400 个并发进程。
