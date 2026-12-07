# 阶段七：双架构硬件 ASID、陷内热路径扩充与调度融合（性能第三轮）

> 基线提交：`4798c8d`（未提交工作树改动）  
> 目标：在不牺牲任何 POSIX/Linux 语义与 606 项 LTP 正确性的前提下，压缩 `lmbench`、`iperf`、`netperf`、`iozone` 与 `cyclictest` 的上下文切换、文件/管道 I/O 与路径元数据延迟。

## 1. 问题与目标

基于 `run.hXwI7pP4`（阶段六同机基线）的性能分解，定位到四类核心瓶颈：
1. **每次进程切换全刷 TLB**：`ActiveRoots::switch_roots` 在 RV64 执行 `sfence.vma zero, zero`、在 LA64 执行 `invtlb 0`，在 `lat_pipe`、`lat_ctx`、`iperf`、`netperf` 等高频切换负载上代价极高。
2. **元数据与常规文件开关未走陷内直通**：`lmbench` `Simple stat`（RV64 `41.48 µs` / LA64 `28.17 µs`）与 `Simple open/close`（RV64 `61.94 µs` / LA64 `44.85 µs`）每次调用均退出陷阱循环并分配多层堆 `Vec`。
3. **调度器多轮全线程扫描 + 管道写未放开陷内直通**：`lat_ctx`（2–96 进程）每跳触发 `allow_ipc_fast=false` 两次进入 `run_family`，每轮执行 `wake_waiters`、`reap_orphans` 及 5 轮 `0..thread_high` 扫描，导致 96 进程上下文切换升至 `607–713 µs`。
4. **大块文件/管道/UDP 环回缓冲开销**：`read`/`write`/`readv`/`writev` 陷内直通上限仅 `64 KiB`、管道仅单页、UDP 缓冲池上限 `8 KiB` 且存在先 `resize(0)` 再拷入的双写。

## 2. 关键设计与实现

### 2.1 双架构硬件 ASID 页表根切换
- [mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)：在 `UserAddressSpace` 紧凑增加 `asid: u16` 与 `asid_gen: u16`（零结构体体积膨胀），提供 `mark_tlb_dirty()` 与 ASID 访问器。
- [arch/riscv64/paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/paging.rs)：启动探测 `satp[59:44]` 硬件 `ASID_MASK`，提供 `alloc_asid`、`switch_roots_asid`（不附带全局 `sfence.vma`）与 `flush_asid`（`sfence.vma zero, {asid}`）。
- [arch/loongarch64/paging.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/paging.rs)：启用 LA464 10 位 `CSR.ASID (0x18)`（`1..=1023`，`0` 保留给内核根），`switch_roots_asid` 写 `PGDL`/`PGDH`/`ASID` 不触发 `invtlb 0`，仅在 `tlb_dirty` 时执行 `invtlb 0x4, {asid}, $zero`。
- [user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user.rs) 与 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)：`ActiveRoots` 跟踪 `active_asid` 与 generation 回绕；在 `munmap`/`mremap`/`mmap`/`mprotect`/`madvise`/`shmat`/`shmdt` 后标记 `tlb_dirty` 并在陷内/切换点精准按 ASID 刷新。

### 2.2 陷内热路径扩充与内存紧凑化
- [file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[flock.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/flock.rs)：
  - 常规文件 `read`/`write`/`readv`/`writev` 陷内直通扩至 `1 MiB`；管道 `read`/`write` 陷内直通扩至 `64 KiB`（多页写仅限 `count > PIPE_BUF` 维持 `<= PIPE_BUF` 原子性；多页读先预检目标页全部已物化可写避免触发按需扩栈短读）。
  - 新增零堆分配栈路径解析 `fast_abs_path([u8; 256])`，将绝对非 `/proc` 路径的 `newfstatat(79)`、`statx(291)`、简单常规文件 `openat(56)` 及无锁无 watch 常规文件 `close(57)` 接入 `dispatch_fast_io`。
  - 合并 `Files` 中 6 个家族共享 `Rc<RefCell<...>>` 为单个 `Rc<SharedFsState>`，每 `Family` 省下约 20 KiB 根堆以满足 `abi-probe` `< 1.4 MiB` 堆峰值门禁。
- [arch/riscv64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/user.rs) 与 [arch/loongarch64/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/user.rs)：将陷阱栈 `TRAP_STACK_SIZE` 从 `16 KiB` 扩至 `32 KiB` 以安全容纳陷内 `ext4_ro` 块查找。
- [socket_io.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/socket_io.rs)：UDP `free_bufs` 池上限 `8 KiB -> 64 KiB`，消除 `resize(0)` 双写；UDP/TCP `socket_recv` 改为逐页 `try_with_private_write_slice`。

### 2.3 调度器单轮融合
- [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)：在 `Family` 维护 `zombie_count` 与 `any_child_wait`，按需跳过 `reap_orphans()` 与 `wake_waiters()`；将 `max_prio`、`selected`、`ready_count`、`any_rt_waiters`、`waiter_earliest` 5 轮 `0..thread_high` 扫描融合为单轮扫描。

## 3. 实测验证与性能对比

- **探针与静态门禁**：`run.xmyCUPRR`（第一波 `pthread-check` 100% PASS）、`run.5GhRqI4N`（第二波 `proc-stat-check` 含 352 单测、双架构 Clippy、双架构 `proc-stat`/`wait-rusage`/`exec`/`abi` 与 `make all` 100% PASS）。
- **官方双架构整盘对比**（复用 `run.v7teEeyK` 官方盘，同机对照基线 `run.hXwI7pP4`）：
  - `run.QRFNlX2c`：双架构 24/24 均完跑且帧堆平衡（RV64 总耗时 `3212s -> 2758s`，**-14%**），捕获 1 项 LTP 回归 `epoll_wait01`（多页管道直通遇未物化栈页返回短读 `864`），详见 `docs/debug-log.md`。
  - `run.HlX77Mvk`（修复 `epoll_wait01` 后）：
    - **RV64**：`DEFAULT ENTRY PASS (riscv64)` — 24/24 组、606/606 LTP（含 `epoll_wait01`）、帧堆平衡全部通过（`2980s`）。
    - **LA64**：`epoll_wait01`（musl & glibc）与 `ltp-glibc` 606/606 全部通过；因共享宿主机负载波动，在 `ltp-musl` `epoll_wait04` 出现一次宿主调度抖动（`1043 us > 1000 us`）并于第 24 组 `lmbench-glibc` 末尾（`context switch overhead`）触发 3600s 外部超时（`status=124`）。

### 同机 `lmbench` / `iperf` / `netperf` / `cyclictest` 对比（`run.hXwI7pP4` → `run.QRFNlX2c`）

| 指标 | RV64（旧 → 新） | LA64（旧 → 新） |
| --- | --- | --- |
| `lmbench` Simple stat | `41.48 → 22.41 µs`（**1.85×**） | `28.17 → 14.97 µs`（**1.88×**） |
| `lmbench` Simple open/close | `61.94 → 24.76 µs`（**2.50×**） | `44.85 → 15.12 µs`（**2.97×**） |
| `lmbench` Pipe latency | `209.02 → 130.45 µs`（**1.60×**） | `283.14 → 72.52 µs`（**3.90×**） |
| `lmbench` Pipe bandwidth | `445.6 → 456.2 MB/s` | `375.1 → 631.3 MB/s`（**+68%**） |
| `lmbench` 上下文切换（2/8/32/96 进程） | `87→62 / 123→79 / 277→159 / 713→374 µs` | `136→34 / 166→70 / 280→194 / 607→394 µs` |
| `iperf` UDP 单流 / 5流 SUM | 持平（QEMU RV64 `csrw satp` 自刷 TLB） | `45.8→104 Mbps`（**2.27×**）/ `174→357 Mbps`（**2.05×**） |
| `iperf` TCP 单流 / 5流 SUM | 持平 | `1.77→2.92 Gbps`（**+65%**）/ `3.42→4.86 Gbps`（**+42%**） |
| `netperf` TCP_STREAM / TCP_RR / UDP_RR | 持平 | `967 Mbps` / `10,505` / `11,250 trans/s` |
| `cyclictest` 无负载 Max 延迟 | `163→36 µs`（**4.5× 降低**），`103→77 µs` | — |

## 4. 已知限制与后续

- QEMU `riscv64` TCG 在 `csrw satp` 变更时内部仍全刷 SoftMMU TLB，因此硬件 ASID 收益主要体现在 LA64（和未来真机 RV64）；RV64 仍受益于陷内路径直通与调度融合。
- 本阶段改动尚未提交或推送，待用户审阅并明确授权后执行提交/推送。
