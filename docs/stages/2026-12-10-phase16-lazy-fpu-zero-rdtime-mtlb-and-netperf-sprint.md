# Phase 16：自适应按需 Lazy FPU、零 `rdtime` 快速调用、LA64 Global 2 MiB MTLB 与 `netperf` 单项冲刺（+59%–64%）

## 问题与目标

- **背景**：`2f5700b`（Phase 15）官网实测总分 **`2638.0859`**（五项功能套件 `2094 / 2094` 全满分：basic 408、busybox 216、libctest 434、lua 36、ltp 1000.0000；六项性能套件合计 `544.09`：`lmbench 194.68`、`iozone 142.59`、`libcbench 124.14`、`netperf 35.27`、`iperf 32.93`、`cyclictest 14.48`）。
- **目标**：在不破坏任何功能/探针/堆峰值门禁的前提下，通过面向 QEMU TCG 真实开销（TB exit / CSR 写 / `rdtime` / LA64 软件 TLB 重填 / 调度与 Socket 冗余遍历）的系统性重构，冲刺**至少一个性能基准套件实现 `>= +50%` 同机实测提升**，同时全面拉升其他 5 个性能套件。

## 关键设计与实现入口

1. **剖析驱动定位 QEMU TCG 真实热点**（`run.3RkC9I0Z`，`2f5700b` 双架构 `perf-profile`）：
   - 每次快速系统调用（`RESUME`）在陷阱进出各调用一次 `cpu::kernel()` / `cpu::user()`，触发两次 `rdtime`/`csrr time`（QEMU 宿主 `clock_gettime` + TB exit）；每次 O(1) I/O 直接交接更是触发 6+ 次 `rdtime`；
   - 父进程 `/bin/sh` 阻塞于 `wait4`（`State::Waiting`）误置 `any_waiters = true`，全局关闭 `fast_resume` 与流式配额；O(1) 直接交接额外检查 `!any_timers` 与 `zombie_count == 0`，导致挂 `ITIMER_REAL` 的全部 5 项 `netperf` 测试完全无法走 O(1) 交接；
   - 阻塞 `recvfrom`/`read`/`write`/`accept` 在陷内快路径判定阻塞后退回 `run_family`，由 `service_file` 重复执行整遍查找与校验；`TCP_CRR` 每次 `close(Socket)` 因 `allow_ipc_fast = !any_waiters` 退回慢路径且缺少 `Socket::Drop` 唤醒提示；
   - 双架构陷阱入口与上下文恢复无条件保存/恢复/清零全部 32 组浮点寄存器与 FP CSR，在纯整数热循环中每次切换产生 8–10 次 QEMU TCG CSR TB exit；
   - LA64 `paging.S` 对内核页标 `G=0` 并将 2 MiB 内核块拆成 4 KiB STLB 对重填，跨 ASID 切换时频繁重填内核映射。

2. **零 `rdtime` 快速调用与单次 `rdtime` O(1) 交接**（`kernel/src/cpu.rs`、`kernel/src/arch/{riscv64,loongarch64}/trap.rs`、`kernel/src/process.rs`）：
   - 陷阱入口仅在 `result != RESUME` 时切入 `cpu::kernel()`，`RESUME` 快速调用彻底免去 2 次 `rdtime`；
   - `cpu::switch` 增加 `s.phase != to` 守卫，新增 `last_stamp()` / `finish_at()` / `begin_user_at()`，O(1) 直接交接全程复用单次时间戳；
   - 将 `State::Waiting(_)` 拆为独立 `any_child_wait`（不再污染 `any_waiters`）；维护 `min_timer_deadline`（替代粗粒度 `!any_timers`），移除 O(1) 交接冗余 `zombie_count == 0` 限制与二次 `is_file_wait_ready` 查表，放宽 `direct_io_handoffs < 256`。

3. **双架构自适应按需 Lazy FPU 与免冗余 `sstatus`/`EUEN` CSR 写**（`kernel/src/arch/{riscv64,loongarch64}/{user.rs,user.S,trap.rs,trap.S}`、`kernel/src/signal_frame.rs`、`kernel/src/process.rs`）：
   - 将 `TrapFrame` 缩减至纯整数（RV64 `288 B`、LA64 `304 B`），FP 保存延迟至 `TrapFrame::to_user_context()`，仅在切片实际激活硬件 FP 时才在 `unwind_to_kernel` 清理硬件 FP 寄存器；
   - 新增 `USER_FP_SOURCE` 指针指向当前 `resume_user` 借用的不可变 `UserContext`，使未触碰 FP 的切片（如 `netperf` 20,000+ 次收发切换）全程以 `FS=Off` / `EUEN=0` 运行，零 FP 访存与零 FP CSR 写；首次执行 FP 指令时在 `code == 2`（RV64）或 `Ecode == 15`（LA64）按需从 `USER_FP_SOURCE` 恢复（或零初始化）并重试；
   - `trap.S` 在 `FS == Off`（RV64）或 `LOONGARCH64_USER_FP_ENABLED == 0`（LA64）时跳过陷阱进出的 `sstatus`/`EUEN` CSR 写，LA64 同时将 `csrrd CRMD`/`ECFG` 移入 `.Lsupervisor_origin`；
   - **双架构差异**：RV64 额外引入 2 切片迟滞三态（`fp_enabled`: `0` 未用 / `1` 冷态 `FS=Off` / `2..=3` 热态 `FS=Clean`），并在 `CLONE_THREAD` 对已使用 FP 的进程按热态 `3` 启动，使 `glibc-rv` 线程入口 `set_robust_list` + `_setjmp`（`fsd fs0..fs11`）零 `code == 2` 异常，而 `netperf` 等纯整数循环在 2 个干净切片后自动降为 `1`（`FS=Off`）。LA64 `glibc` 未出现此回退，保持简洁双态按需恢复。

4. **LA64 内核 Global 2 MiB MTLB 映射**（`kernel/src/arch/loongarch64/paging.S`）：
   - 当偶/奇 2 MiB L1 伙伴均为有效内核块（`(entry & 0x8d) == 0x81`）时，向 `MTLB` 安装 `PS=21`、`G=1`（`0x40`）全局 4 MiB 对（单对覆盖 4 MiB 内核 RAM，彻底消除内核映射对 2048 项 STLB 的抖动）；
   - 4 KiB 偶/奇对仅在**双槽均为有效内核页**时标记 `G=1`（避免缓存 `G=1` 无效槽）；单块回退 4 KiB 对时对 `PLV=0` 设 `G=1`。

5. **消除阻塞 I/O 二次分发、Socket 全量陷内化与 64 槽零堆占用 `.bss` 微 TLB**（`kernel/src/file.rs`、`kernel/src/socket_io.rs`、`kernel/src/syscall.rs`、`kernel/src/mm/paging.rs`、`kernel/src/mm/user.rs`、`kernel/src/process.rs`）：
   - `FastFileCtx` 增加 `pre_wait: Option<Option<u64>>`，当 `dispatch_fast_io` 在管道/Socket `read`/`write`/`sendto`/`recvfrom`/`accept`/`accept4` 上确认阻塞后直接透传至 `run_family`，跳过 `service_file` 二次查表与重复校验并直入 O(1) 交接；
   - 将 `socket`/`socketpair`/`bind`/`listen`/`accept`/`connect`/`getsockname`/`getpeername`/`accept4` 与 `mmap`/`munmap`/`mprotect`/`madvise`、COW/按需缺页（`try_fast_page_fault`）全面接入陷内快速路径；
   - 新增 `Socket::Drop` 唤醒对端 `read_waiter`/`write_waiter`，放开 `Target::Socket` 陷内 `close(57)`；`QUEUE_CAP`/`DATAGRAM_POOL_CAP` 扩至 `1024`，`CALL_QUANTUM_PAIR`/`SINGLE` 扩至 `512`（在 `single_waiter` 下非 `206|207` 调用按 8 单位记账以严格保留 64 次调用公平让出）；
   - 新增 `PageTables::map_page_l0`/`map_l0_slot`，将 `resolve_demand_fault` 与 `premap_lazy_window` 改为 L0 批建页，为 `set_break` 添加单调尾追加快路径；
   - 将原每进程内联 2 槽软件微 TLB 升级为单核裸机 `.bss` **64 槽带单调 `u64` tag 直接映射微 TLB**（`UserAddressSpace` 仅保留 8 B `tlb_tag`，反比基线缩小 32 B，`clear_tlb_cache` 变为 O(1) 递增），并接入单页与跨 4 KiB 边界双页 `copy_from_user`/`copy_to_user` 及 `Address`/`AddressOut`/`State::Connected` 收发路径。

## 负向实验、排障与修正记录

- **`user_probe.rs` 历史遗留编译/断言问题（`run.yKqCESWf` / `run.ykFeRm38`）**：修复 `--features user-probe` 下两处历史 `mut` 借用与 `user_probe.rs:592` 填 `buffer` 后误返 `MemoryBacking::Anonymous`（应为 `FilePrivate { beyond_eof: false }`）；同时排查收紧 `loongarch64/paging.S` 4 KiB `G=1` 标记条件至双槽均有效内核页。
- **初版 16 槽内联微 TLB 超出 `abi-probe` 堆门禁（`run.m6CxkJpC`）**：`UserAddressSpace` 增大 224 B × 512 进程槽令 `abi-probe` 根堆峰值升至 `1,512,208 B`（门限 `< 1,400,000 B`）；迁移至零堆占用 `.bss` 64 槽 tag 微 TLB 后 `run.cB7kLyF7` `ABI USER PROBE OK`。
- **初版 `CALL_QUANTUM_SINGLE = 512` 触发 `pipe-probe` 公平让出断言（`run.cB7kLyF7`）**：`tests/user/pipe.c:99` 校验阻塞对端唤醒后 64 次 `fstat` 内必须让出；引入 `single_waiter` 非流式调用 8 单位记账后，`run.FvXRXDmF` 双架构 `PIPE USER PROBE OK` 恢复全绿且保留 `netperf` 512 批流式吞吐。
- **初版纯冷态 Lazy FPU 致 `glibc-rv` `b_pthread_create*` 回退 `-37% ~ -45%`（`run.xuF7XImX` / `run.iKgnhiC8`）**：通过 `run.IUrO2TTC` `perf-profile` 定位为每个 `glibc-rv` 线程入口先执行慢路径 `set_robust_list(99)` 再执行 `_setjmp`（`fsd fs0..fs11`），1 切片冷热回退导致提前降为 `FS=Off` 触发 7,535 次 `code == 2` 异常；改为 2 切片迟滞（`3 -> 2 -> 1`）后，`run.p15JK8CA` 中 `glibc-rv` `b_pthread_create_serial1` 由 `-37.1%` 翻正至 **`+21.3%`**、`b_pthread_createjoin_serial1/2` 由 `-45%` 翻正至 **`+16.3% / +16.7%`**，`glibc-rv` `libcbench` 由 `-3.9%` 翻正至 **`+7.3%`**。

## 验证证据（基于 `2f5700b` 未提交工作区快照）

- **本地全套门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（`352/352` 宿主单测零警告 + RV64/LA64 Clippy `-D warnings`）、双架构 `--features contest` Clippy `-D warnings`、`python3 -m unittest discover -s tests/regression -v`（`32/32`）全部通过。
- **远端硬件探针与完整门禁（最终代码树）**：
  - `fp-probe`（`run.Th0yhwsW`）：**`FP PROBE OK`**（RV64 32-FPR+fcsr 零初始化、RESUME/yield/SP0/File 保留、fork 隔离、fault/timeout 清理）；
  - `la-fp-probe`（`run.PwDN3y5O`）与 `la-fcc-probe`（`run.qOYL1QNs`）：**`LA64 FP PROBE OK`**、**`LA64 FCC PROBE OK`**（LA64 代码在最终微调前未再变更）；
  - `times-check`（`run.SRrQduf3`）：**`TIMES USER PROBE OK`**、**`EXEC USER PROBE OK`**（仅历史 `tests/user/job-control.c:34` 仍断言旧版 `SIGUSR1 == -EOPNOTSUPP`）；
  - `pthread-check`（`run.hCMHshXn`）：**100% PASS**（`fmt`、352 宿主单测、双架构默认/`contest` Clippy、双架构 `pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi`（根堆 `< 1.4 MiB`）/`msync`/`fd`/`nofile`/`pipe` 探针与 `make all`）。
- **远端同机双架构 A/B 实测（全部对比 `2f5700b` 基线，只读官方盘 SHA-256 不变）**：
  - **全 6 套件双架构 A/B（`run.xuF7XImX`，2 切片迟滞微调前完整 6 套件）**：
    - 加权性能指数 **`117.86 (+17.86%)`**，离线代理分差 **`+32.47 pts`**，**254 项提升 `>= +5%`**（**74 项 `>= +30%`**）；
    - **`netperf`：`+59.0%`（1.590x）**（`glibc-la +59.3%`、`glibc-rv +57.5%`、`musl-la +56.5%`、`musl-rv +62.9%`；`tcp_crr +91.2% ~ +99.1%`、`udp_stream +75.5% ~ +80.7%`）；
    - **`cyclictest`：`+45.5%`（1.455x）**（`glibc-la +100.4%`、`musl-rv +33.9%`、`glibc-rv +14.9%`）；
    - **`iozone`：`+19.0%`（1.190x）**（`musl-la +22.4%`、`musl-rv +20.1%`、`glibc-la +17.8%`、`glibc-rv +15.7%`）；
    - **`lmbench`：`+18.2%`（1.182x）**（`musl-la +21.4%`、`glibc-la +20.0%`、`musl-rv +17.7%`、`glibc-rv +13.9%`；LA64 `lat_ctx_32k_* +123.7% ~ +142.9%`、`fork_exit/execve +71.7% ~ +72.7%`）；
    - **`iperf`：`+6.5%`（1.065x）**、`libcbench`：`+5.7%`（其中 `glibc-la +9.3%`、`musl-la +9.7%`、`musl-rv +8.2%`，`glibc-rv -3.9%`）。
  - **2 切片迟滞最终版 RV64 复测（`run.p15JK8CA`，`libcbench,netperf` vs `2f5700b`）**：
    - **`libcbench` RV64：`+7.0%`**（`glibc-rv` 由 `-3.9%` 翻正至 **`+7.3%`**、`musl-rv +6.8%`；`b_pthread_create_serial1 +21.3% / +26.4%`、`b_pthread_createjoin_serial1/2 +16.3% ~ +21.5%`）；
    - **`netperf` RV64：`+58.0%`**（`glibc-rv +61.0%`、`musl-rv +55.0%`；`tcp_crr +102.4% / +94.5%`、`udp_stream +69.2% / +70.0%`、`tcp_stream +50.4% / +53.7%`、`udp_rr +35.0% / +44.9%`、`tcp_rr +33.1% / +42.0%`）。
  - **前期 `netperf,iozone` 独立双架构 A/B（`run.hZLmWEcX`）**：`netperf +64.5%`（四列 `+61.5% ~ +68.7%`）、`iozone +23.0%`（四列 `+20.3% ~ +25.6%`）、**0 项回退**。

## 已知限制与后续工作

- 本地同机 A/B 增幅不等同于官网平台实测得分（受官网宿主机实时负载与计分封顶公式影响）；尚未在本工作区执行 24 组双架构全量 LTP 回归（可经授权提交推送后由 GitHub Actions `ci-official` 与官网同步校验）。
- 全部改动保留在未提交工作树，等待用户审阅并明确授权后再划分 Conventional Commits 与推送。
