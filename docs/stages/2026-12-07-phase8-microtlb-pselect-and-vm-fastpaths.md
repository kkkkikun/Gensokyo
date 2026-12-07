# 阶段八：软件 micro-TLB、陷内 `pselect6`/`ppoll`、VM 精准刷表与并发片配额调优（性能第四轮）

> 基线提交：`533f73d`（未提交工作树改动）  
> 目标：面向官网榜单高权重性能项（`iozone`、`iperf`、`netperf`、`libcbench`、`lmbench`），在不破坏 POSIX/Linux 语义、双进程公平性与 606 项 LTP 的前提下，压低全链路热路径开销。

## 1. 问题与目标

基于阶段七实测（`run.QRFNlX2c`）与官网第 10 轮成绩（`4798c8d`，总分 `2,456.90`）的逐项拆解：
1. **`iozone` 单/四进程瓶颈**：每次 1 KiB `read`/`write`/`pread`/`pwrite` 均做完整 3 级软件页表遍历（`translate_user`）及 `Node::clone()`；4 进程并发段因 `CALL_QUANTUM_SHARED = 32` 每 32 KiB 即切换一次进程，吞吐跌至单进程一半。
2. **`iperf` / `netperf` 与 `lmbench Select` 瓶颈**：`iperf3`（TCP/UDP）与 `lmbench Select on 100 fd's` 高频调用 `pselect6(72)`，每次均退出陷阱循环、堆分配 `Box<SelectFds>` 再回写释放。
3. **`libcbench` 线程与分配器瓶颈**：`b_pthread_createjoin_serial1/2` 与 `b_pthread_create_serial1` 占 `libcbench` 总耗时 65%（`4.6s`），`b_malloc_sparse/bubble` 占 `1.1s`；此前 `UserEvent::Memory` 对每次 `mmap`/`munmap`/`mprotect`/`madvise` 无条件调用 `restore_kernel()` 与 `mark_tlb_dirty()`（即使仅操作未物化 `Reserved` 页），且 `madvise_range` 每页执行 3 次二分查找。

## 2. 关键设计与实现

- **16 字节软件 micro-TLB 缓存**（[mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)）：在 `UserAddressSpace` 内置单槽私有非共享页缓存 `(tlb_va, tlb_pa | writable)`（仅增 16 B，保持 `abi-probe` `< 1.4 MiB` 堆峰值门禁），命中时直接跳过 3 级页表遍历与 `owned_page` 查表；在所有 `unmap`/`protect`/`madvise`/`fork_cow`/`resolve_cow_fault`/`brk` 收缩与 `mark_tlb_dirty()` 处统一清空，保证零陈旧别名。
- **VM 精准刷表与线性 `madvise`**（[mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs)、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）：
  - `UserEvent::Memory` 仅在 `SYS_MREMAP` 或 `uses_shadow_tables()` 时调用 `restore_kernel()`；`mmap`/`munmap`/`mprotect`/`madvise` 仅在实际修改或建立硬件 PTE 时置 `tlb_dirty`（同步覆盖 LA64 负 TLB 项失效语义），未物化 `Reserved` 页的 `mmap`/`mprotect` 零切根、零刷表。
  - `madvise_range` 改用单次 `partition_point` 切片扫描替代每页 3 次 `binary_search`；`wake_futex_address` 先查私有等待者再按需计算共享 key。
- **零堆分配陷内 `pselect6(72)` / `ppoll(73)` 与零克隆 I/O**（[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)）：
  - `pselect6`（无信号掩码切换、已有就绪 FD 或 0 超时）与 `ppoll`（`<= 16` FD）全部在栈上完成扫描与结果回写，零堆分配、零陷阱退栈。
  - 消除 `dispatch_fast_io` 中 `read`/`write`/`pread64`/`pwrite64` 的 `Node::clone()`。
- **细粒度陷内配额**（[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）：区分 `CALL_QUANTUM_SOLO = 1024`（单线程且无等待者）、`CALL_QUANTUM_SINGLE = 64`（存在等待者，严格维持 `pipe-probe` 公平性）、`CALL_QUANTUM_SHARED = 256`（2–8 就绪线程，大幅减少 4 进程 `iozone` 与双进程 `iperf` 切换）与 `CALL_QUANTUM_CONTENDED = 16`（>8 就绪线程）；存在 RT 等待者时仍强制 `fast_budget = 0`。

## 3. 实测验证与性能对比

- **探针与静态门禁**：`run.5PA9b9dM`（`pthread-check` 100% PASS：352 单测 + 双架构默认/`contest` Clippy + 全套双架构探针含 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi`/`msync`/`fd`/`nofile`/`pipe` + `make all`）。
- **独立双架构官方盘基准**（复用 `run.v7teEeyK` 官方盘，同机对照阶段七 `run.QRFNlX2c`）：

| 基准项 | RV64（阶段七 → 阶段八） | LA64（阶段七 → 阶段八） | 证据 |
| --- | --- | --- | --- |
| `iperf` UDP 单流 | `58.6 → 239 Mbps`（**4.08×**） | `104 → 363 Mbps`（**3.49×**） | `run.bALx0HpO` |
| `iperf` UDP 5流 SUM | `207 → 453 Mbps`（**2.19×**） | `357 → 716 Mbps`（**2.01×**） | `run.bALx0HpO` |
| `iperf` TCP 单流 | `2.09 → 5.05 Gbps`（**2.42×**） | `2.92 → 6.63 Gbps`（**2.27×**） | `run.bALx0HpO` |
| `iperf` TCP 5流 SUM | `3.83 → 6.13 Gbps`（**+60%**） | `4.86 → 7.31 Gbps`（**+50%**） | `run.bALx0HpO` |
| `netperf` TCP_STREAM | `622 → 741 Mbps`（**+19%**） | `967 → 1,300 Mbps`（**+34%**） | `run.bALx0HpO` |
| `netperf` TCP_RR / UDP_RR | `6301/6727 → 6510/6977` | `10505/11250 → 11435/13256` | `run.bALx0HpO` |
| `iozone` 单进程 `rewrite`/`reread`/`fread` | `227k→255k` / `223k→254k` | `351k→427k` / `345k→441k` / `210k→388k`（**+85%**） | `run.tiXQf5Fe` |
| `iozone` 4进程 `writers`/`readers`/`freaders` | `130k→210k (+62%)` / `148k→241k (+63%)` / `101k→229k (+126%)` | `185k→294k (+58%)` / `211k→330k (+56%)` / `212k→353k (+67%)` | `run.tiXQf5Fe` |
| `libcbench` `pthread_createjoin_serial1/2` / `create_serial1` (RV64 musl) | `1.65→1.24s (-25%)` / `1.69→1.30s (-23%)` / `1.27→0.86s (-32%)` | — | `run.fqucmoUH` |

## 4. 已知限制与后续

- 本阶段尚未运行完整 24 组 `default-entry-check`（已通过全部 352 单测、全套双架构探针及 `libcbench`/`net`/`iozone` 官方盘基准；可在推送后由 GitHub Actions `ci-official` 并行复核全套 24 组）。
- 改动尚未提交或推送，待用户审阅并明确授权后执行提交/推送。
