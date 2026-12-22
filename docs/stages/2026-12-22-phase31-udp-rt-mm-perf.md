# Phase 31：UDP / `pselect6` / `futex` / `rt_sigprocmask` Express 通道、批量 `munmap` / `mprotect` 与 `cyclictest` RT 护窗优化（本地 WSL2 闭环）

## 1. 背景、目标与环境边界

- **基线版本**：`HEAD = 764aea4`（已推送至 `origin/main`），对应最近一轮官网实测总分 **`2701.11`**（第 28 名；第 10 名 `2730`、榜首 `2760`），五项功能 **`2094/2094`** 全满分（LTP 合计 `20,482`），性能六项为 `lmbench 232.29`、`libcbench 134.40`、`iozone 154.55`、`iperf 36.25`、`netperf 37.13`、`cyclictest 12.50`。官网明细已录回 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md)。
- **目标**：在远程测试服务器暂时不可用期间，切换至本地 WSL2 环境以**双架构 `perf-profile` 剖析驱动**、**同机 2 轮交错 ABBA（`764aea4` vs 候选树）判优**的方式继续压榨 `iperf`、`cyclictest`、`libcbench`、`netperf` 与 `lmbench` 剩余内核热点，同时确保 24 组功能完整性与 `iozone` 无系统性回退。
- **环境差异与诚实边界（必须与真实内核提升严格区分）**：
  1. **QEMU 版本与网络参数**：本地 WSL2 使用 `/home/kikun/.local/bin/qemu-system-{riscv64,loongarch64}`（**QEMU 9.2.1**，编译未含 libslirp `-netdev user`），与远端/比赛平台的 QEMU 10.0.2 不同。本地隔离快照通过仅在临时目录改写 `QEMU_CONTEST_DEVICES=0`（`-nic none`，仓库跟踪脚本未改）运行，所有 `iperf`/`netperf` 走内核环回套接字不受影响。
  2. **本地宿主调度抖动特征**：WSL2 / Windows Hyper-V 存在偶发 `5–10 ms` vCPU 抢占停顿与短时间片时钟波动，表现为：(a) `cyclictest` 单样本 `Max` 在**空载单线程 `NO_STRESS_P1`** 上于 `base`/`cand` 两侧同等出现 `4,000–12,000 µs` 尖峰，因此实时路径真收益须以多轮 `STRESS_P8 Avg`、`STRESS_P1 Avg` 与 `Min` 判定；(b) `libcbench` 纯用户态极短用例（`b_string_*`、`b_malloc_tiny*`、`0.01–0.04 s`）受单轮笔记本频率抖动影响显著；(c) 未设 `ENOUGH` 的官方 `lmbench` 在 WSL2 易触发 `get_enough() -> 1,000,000 µs` 回退导致 `lat_fs` 跑满 65,536 节点并撞 `3600 s` 外层超时；(d) LTP 零超时时延用例 `epoll_wait04`（阈值 `< 1000 µs`）在 WSL2 下测得 `1097–1322 µs`（与 Phase 7 / Phase 11–13 已记录的宿主抖动一致）。
  3. **不可折算官网分**：本文一切本地 ABBA 比值仅反映同机相对加速，不折算或宣称为官网实测得分；本地 WSL 仅安装 `riscv64-linux-gnu-gcc`（无 `loongarch64-linux-gnu-gcc`），LA64 用户态覆盖由双架构 `ramfs-probe`、双架构分页/OOM 自检、双架构 2 轮 ABBA 及双架构官方原盘 24 组回归验证。

## 2. 剖析依据与四组核心改动

本地双架构 `perf-profile`（`logs/local/prof-p31-b1/logs/prof/{riscv64,loongarch64}.profile.txt`）定位出四大内核热点：
1. `iperf` UDP 吞吐受限于 `write`/`read` 走全陷阱、`Weak::upgrade()` 路由引用计数抖动与跨 4 KiB 页数据报回退；`lmbench Select on 100 fd's` 与 `iperf`/`netperf` 高频 `pselect6(72)`、`clock_gettime(113)`/`gettimeofday(169)` 仍走完整陷阱保存/恢复。
2. `libcbench-musl-la` 中 `munmap(215)` 占总墙钟 **`11.8%`（`569 ms`，均次 `94.0 µs`）**，源于逐页 `OwnedFrames::drop` 与逐页 `OwnedTableStore::owns()` 线性扫描；`libcbench-musl-rv` 中 `futex(98)` 有 `27,831` 次慢路径调用、`rt_sigprocmask(135)` 有 `29,878` 次调用，`pthread_create` 触发连续未映射页 `mprotect(PROT_NONE -> RW)`。
3. `cyclictest-glibc` 中调度扫描占总耗时 **`39.0%`（RV64，均次 `108 µs`）** 与 **`30.6%`（LA64，均次 `73 µs`）**，400 线程 `hackbench` 在关闭中断的 S/PLV0 态扫描与系统调用会跨越即将到期的 `SCHED_FIFO/RR` 唤醒时刻。
4. LA64 `lat_ctx 16p..96p` 超出 LA464 8 路 STLB 组相联引发高频 `loongarch64_tlb_refill`，每次无条件溢出 `$t1..$t5` 并在用户页上执行内核 `G=0x40` 伙伴检查；双架构陷内管道直切在活跃 FP 时直接放弃，且 `bw_file_rd` 64 KiB 读超过旧 16 KiB `express_read_cross` 上限。

### 改动 A：6 参数调用者保存 Express ABI 与 UDP / `pselect6` / 时钟 / `rt_sigprocmask` / `futex` 快路径

- **入口**：[riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)、[riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[socket_io.rs](../../kernel/src/socket_io.rs)、[file.rs](../../kernel/src/file.rs)、[task/signal.rs](../../kernel/src/task/signal.rs)、[process.rs](../../kernel/src/process.rs)。
- **机制**：
  - 将 `riscv64_express_io` / `loongarch64_express_io` 扩展为 6 参数 ABI（`a0..a5, nr`），将 `clock_gettime(113)`、`gettimeofday(169)`、`pselect6(72)`、`rt_sigprocmask(135)`、`futex(98)` 经 `.Ltry_fs_meta` 路由至调用者保存 Express 通道；`SliceCache.select_page` 为 `dispatch_fast_pselect6` 缓存 `fd_set` 物理页（单次页表遍历）。
  - 为 `Socket` 维护无锁 `DATAGRAM_ROUTE_GEN`（`Drop` 仅在 `self.datagram` 时递增）与 `CachedDatagramRoute`（同时保存 `Weak` 与校验后 `*const RefCell<Socket>`，代数匹配时跳过 `Weak::upgrade()` 原子计数），支持 2 页跨界缓冲的 `try_express_udp_write`/`try_express_udp_read`；`FastFileCtx` 新增 `cached_udp_fd`/`cached_udp_desc` 消除重复 FD 查找，`CALL_QUANTUM_PAIR` 调至 `896`。
  - `SignalState::apply_sigprocmask_raw` 支持无待决信号、单页 `set`/`oldset` 的 `express_sigprocmask_rust`；`express_futex_rust` 在 `no_futex_waiters`（同时在完整扫描与 `service_futex` 阻塞挂起时维护）下直通 `FUTEX_WAKE -> 0`，以及无超时且 `*uaddr != val` 的 `FUTEX_WAIT -> -EAGAIN`；`exit_thread` 通过 `finish_thread_and_wake` 返回首个被唤醒等待者并设 `fast_resume` 直接交接。
  - **关键拆冷不变量**：`express_udp_io` 与非 `62..=70` 分发入口 `express_non_io_rust` 均标 `#[inline(never)]`，保持 `riscv64_express_io`（`0x53c` B）与 `loongarch64_express_io`（`0x708` B）紧凑，避免 `iozone` 跨页 I/O 栈帧膨胀。

### 改动 B：批量 `munmap` / 物理帧释放、`mprotect` 未映射快路径与 LA64 TLB/重填优化

- **入口**：[mm/mod.rs](../../kernel/src/mm/mod.rs)、[mm/owned.rs](../../kernel/src/mm/owned.rs)、[mm/user.rs](../../kernel/src/mm/user.rs)、[mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)、[loongarch64/paging.S](../../kernel/src/arch/loongarch64/paging.S)。
- **机制**：
  - `FrameAllocator::deallocate_ranges` 在单次借用内缓存区域索引并合并 `cursor` 回退，经 `FramePool::deallocate_ranges` 与 `OwnedFrames::into_raw_range` 在 `unmap_region` 中以 64 项为批释放 `UserFrame::Private`；`OwnedTableStore::verify_owned_table` + `clear_slot_verified` 每 2 MiB L0 表仅校验一次所有权（新增宿主单测 `batch_deallocate_ranges_handles_multi_region_and_errors`，累计 **368** 项）。
  - `protect_region` 在非影子表且按需匿名模式下对连续未映射区间走单次 `partition_point` 零 PTE/TLB 快路径（覆盖 `pthread_create` 线程栈 `mprotect(PROT_NONE -> RW)`）。
  - LA64 `resolve_demand_fault` 对按需零页默认仅精准刷新 `page_va & !0x1fff`（仅当尾部偶数页与已映射奇数伙伴共享 8 KiB STLB 对时才走整 ASID 标脏），避免每 64 KiB 触发全 ASID `invtlb 0x4`；`loongarch64_tlb_refill` 保持 L1 热 `LOONGARCH64_REFILL_SCRATCH`，4 KiB 热路径仅保存 `$t1..$t3`（`$t4..$t5` 推迟到冷路径 `.Lrefill_block`），用 `bstrins.d` 替代掩码寄存器并新增 2 指令 `PLV != 0` 用户页快速退出。

### 改动 C：`cyclictest` RT 护窗、扫描中途抢占与惰性 FP 停泊 / 64 KiB `express_read_cross`

- **入口**：[process.rs](../../kernel/src/process.rs)、[riscv64/user.rs](../../kernel/src/arch/riscv64/user.rs)、[loongarch64/user.rs](../../kernel/src/arch/loongarch64/user.rs)、[riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)。
- **机制**：
  - 定义 `RT_GUARD_TICKS`（约 `100 µs`：RV64 @ 10 MHz 为 `1_000`，LA64 @ 100 MHz 为 `10_000`）：`SCHED_OTHER` 在存在睡眠 RT 线程时将定时抢占与 `fast_resume`/`direct_io_handoffs` 截止点提前 `RT_GUARD_TICKS`，在 `try_fast_page_fault`、`0..thread_high` 扫描（每 32 槽）及 `has_file_wait` 重试前检查护窗，并在最终 `100 µs` 内于核内平滑等待至精确唤醒时刻，防止 400 线程 `hackbench` 跨越 `SCHED_FIFO/RR` 截止点。
  - 双架构新增 `park_user_fp_for_switch`：陷内管道切换 `try_in_trap_pipe_switch` 遇活跃用户 FP 时仅保存当前源 FP 并关闭硬件 FPU，不再直接放弃直切（RV64 返回 `RESUME_WITH_SSTATUS` 同步写回 `sstatus.FS=Off`，LA64 同步写 `CSR_EUEN`）。
  - `express_read_cross` / `express_read_cross_multi` 扩至 17 段（64 KiB，覆盖 `lmbench bw_file_rd`，保留 `read02` `EFAULT` 的 EOF 回退契约）。

## 3. 保留的负向实验与缺陷修正

1. **放弃 `limits.nodes = 131072`（[overlay.rs](../../kernel/src/fs/overlay.rs)）**：超出 `ramfs` 内部最大节点上限导致启动即报 `root namespace allocation failed`，立即回退至 `65536`。
2. **放弃 LA64 `paging.S` 使用 `CSR.SAVE1..3` 替代静态草稿区**：虽通过分页自检，但 2 轮 ABBA 实测 QEMU TCG 下 `csrwr`/`csrrd` 调用 C helper 并打断 TB 链接，使 LA64 `Pipe latency` 反降 `-3.4% / -4.2%`（`+1 µs`）；已回退至 `LOONGARCH64_REFILL_SCRATCH` 并仅保留 3 寄存器保存 + `bstrins.d` + `PLV != 0` 快速退出。
3. **修复 Batch 1 `cyclictest STRESS` 回退（`-15.1%`）与 `rt_all_sleeping` 护窗绕过**：初版 `try_fast_page_fault` 漏检 `rt_deadline` 且 `rt_all_sleeping` 未扣除 `RT_GUARD_TICKS`，导致 `fast_resume` 与扫描穿透护窗；补齐后 `STRESS_P8 Avg` 反超 `+26%～+69%`。
4. **修复 `express_udp_io` 误内联导致的 `iozone` 确定性回退**：首轮全量 2 轮 ABBA（`ab-p31-final`）捕获 `glibc-rv iozone` 11 项双轮一致回退（`-10%～-23%`）及 `musl-la auto_reread` 双轮一致 `0.567× (-43.3%)`；`nm -n -S` 实锤 `#[inline(always)] express_udp_io` 在 `try_express_io` 中被双次内联，叠加非 I/O 分支使 `riscv64_express_io` 膨胀 `0x4e0 -> 0xb54`、`loongarch64_express_io` 膨胀 `0x690 -> 0xe70`（跨 `0x8027d000` 页界）。改为 `#[inline(never)]` 并拆出 `express_non_io_rust` 后，两函数缩回 `0x53c` / `0x708`，复测 `ab-p31-iozone-lm` `iozone` 总体翻正至 **`1.004× (+0.4%)`**（`musl-rv +6.1%`、`musl-la +3.4%`）。

## 4. 实际验证证据（未提交工作树）

- **被测代码快照**：未提交工作树（基线 `HEAD = 764aea4`），`git diff -- kernel/src | sha256sum` = `1488e6d5ec6291e4c38e55e7f755547c15d78d80694849f8bc8f8f82da8872b3`；`make all` 产物 `kernel-rv` = `8dc3ac7a2b174461638ddcbb68d0fa77a0bc499f762c9f08f057ea12d87f863f`，`kernel-la` = `8447c165234ed30682e30a0ea1bc422fe92aa3c9f9353e4f524e0c2ccc4cf625`。
- **本地静态门禁与安全探针**：
  - `cargo +nightly-2025-05-20 fmt --all -- --check`：PASS；
  - `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**368/368 PASS**（`--features ramfs-probe` **370/370 PASS**）；
  - 6 组 Clippy `-D warnings`（`riscv64`/`loongarch64` × default / `contest` / `disk-suite`）：**0 告警**；
  - `python3 -m unittest discover -s tests/regression -v`：**36/36 OK**；
  - 双架构内核探针与 RV64 用户探针全绿：`ramfs-probe`（双架构）、`msync-probe`（RV64）、`shared-probe`、`persistent-probe`、`pthread-probe`（RV64）、`thread-probe`、`exec-probe`、`abi-probe`（`< 1.4 MiB` 根堆门禁）、`readv-probe`、`nofile-probe`（RV64）、`pipe-probe`（RV64 64 次调用公平性）、`fp-probe`（RV64 32-FPR 惰性保存）、`vm-probe`、`times-probe`，以及双架构 `paging-normal` / `paging-ro-write` / `paging-text-write` / `heap-oom` / `debug boot` 与 `make all` ELF64 检查。
- **同机 2 轮交错 ABBA 性能对照（本地 WSL2 QEMU 9.2.1，vs `764aea4`，离线比值不等同官网得分）**：
  - **5 套件 2 轮 ABBA**（`logs/local/ab-p31-final/logs/perf-ab/report.md`，8/8 次运行 `QEMU=0`，候选 4 次全部 `balanced=true`）：
    - **`iperf`**：**`1.247× (+24.7%)`**（`glibc-la +26.7%`、`glibc-rv +30.1%`、`musl-la +16.8%`、`musl-rv +25.4%`；四列 12 项 UDP 全线 **`+45.3%～+72.6%`**，TCP 0 回退）；
    - **`netperf`**：**`1.042× (+4.2%)`**（`glibc-la +10.1%`、`glibc-rv +1.9%`、`musl-la +1.8%`、`musl-rv +3.1%`；注：`base/netperf/glibc-rv/udp_stream` 缺 1 样本，候选四列全齐）；
    - **`cyclictest`**：**`1.287× (+28.7%)`**（剔除 WSL2 `Max` 宿主尖峰，真实核内延迟 `STRESS_P8 Avg` **`glibc-la +69.2%`**［`93.25 -> 55.12 µs`］、**`musl-rv +67.7%`**［`148.12 -> 88.31 µs`］、**`glibc-rv +44.4%`**［`182.4 -> 126.4 µs`］；`STRESS_P1 Avg` `glibc-la +23.1%`、`musl-rv +21.8%`）；
    - **`libcbench`**：**`1.044× (+4.4%)`**（`glibc-la +10.3%`、`musl-la +13.3%`，体现批量 `munmap` + LA64 精准 `invtlb` 收益；RV64 两列受短用例抖动呈 `-1.4% / -3.5%`）。
  - **拆冷修复后 `iozone` + 专项 `lmbench` 2 轮 ABBA**（`logs/local/ab-p31-iozone-lm/`，16/16 次运行 `QEMU=0`，候选 8 次全部 `balanced=true`）：
    - **`iozone`**：**`1.004× (+0.4%)`**（`musl-rv +6.1%`、`musl-la +3.4%`，彻底消除 `express_udp_io` 膨胀回退）；
    - **专项 `lmbench`（`ENOUGH=5000`）**：`Select on 100 fd's` 四列一致提速 **`+24.6%～+89.5%`**（LA64 `3.09 -> 1.63–1.66 µs`、RV64 `4.20–4.71 -> 2.60–3.78 µs`）；RV64 `bw_file_rd io_only` **`+21.7%～+27.1%`**、LA64 `open2close` **`+9.8%～+18.4%`**；RV64 `Pipe latency` **`+1.5%～+5.0%`**（LA64 `Pipe latency` 微偏 `-2.8% / -4.7%` 约 `0.9–1.4 µs`）。
- **本地官方只读原盘 24 组双架构回归**（`logs/local/default-entry-p31/evidence/`，只读原盘 SHA-256 前后完全一致，`0 PANIC`）：
  - 前 22 组经 `scripts/check-default-entry.py` 原始逐组校验器严格核验：
    - **RV64**：`basic-musl/glibc`（各 32 例 / 上游 30/30）、`busybox-musl/glibc`（各 53/53）、`lua-musl/glibc`（各 9/9）、`netperf`（5/5）、`iperf`（6/6）、`libcbench`（27/27）、`libctest-musl`（**217/217**）、`libctest-glibc`（177/217）、`iozone`（7/8）、`unixbench`（24/24）、`cyclictest-musl/glibc`（4/4 + `kill hackbench: success`）全部 **PASS**；`ltp-musl = 5,063 passed / 1 failed / 0 broken`、`ltp-glibc = 5,141 passed / 1 failed / 0 broken`，唯一失败均为宿主时钟抖动项 `epoll_wait04`（`1234 µs` / `1322 µs > 1000 µs`）。
    - **LA64**：上述 20 组全部 **PASS**（`libctest-musl = 217/217`、`libctest-glibc = 179/217`），**`ltp-glibc = 5,192 passed / 0 failed / 0 broken`**（含 `epoll_wait04` 全绿）、`ltp-musl = 5,088 passed / 1 failed / 0 broken`（唯一失败亦为 `epoll_wait04` `1097 µs`）。
    - 第 23–24 组 `lmbench-musl`/`lmbench-glibc` 在 WSL2 触发已知 `get_enough() -> 1,000,000 µs` 宿主抖动回退并撞 `3600 s` 外层超时（`QEMU=124`）；全部 12 次本地正常关机候选快照（覆盖 `iperf`/`netperf`/`cyclictest`/`libcbench`/`iozone`/`lmbench`）均通过 `heap balanced=true` 与 `frames balanced=true` 审计。

## 5. 已知限制与后续工作

- 本地 WSL2 缺乏 `loongarch64-linux-gnu-gcc`（未重跑 LA64 专属 C 探针 `la-fp-probe`/`la-fcc-probe`/`pipe-probe loongarch64`）与低噪声 `QEMU 10.0.2` 环境，最终 `lmbench` 整盘完跑与真实平台分数仍以官网实测或远端服务器恢复后复验为准。
- 全部改动留在未提交工作树，等待用户审阅并授权按模块拆分提交及推送官网实测。
