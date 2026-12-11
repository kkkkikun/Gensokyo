# Phase 17：零拷贝 COW 环回流、128B 展开拷贝、零 `rdtime` 看门狗与 `hackbench` 堆背压修复

## 1. 问题与目标

基于基线提交 `4909653`（Phase 16；官网实测总分 `2638.63`，其中 `lmbench` 升至 `198.82 (+4.14)`、五项功能仍全满分，但 `cyclictest` 降至 `12.94` 且 `glibc-la = 4.15` / `glibc-rv = 4.0`，与本阶段复现的 `hackbench` `ENOMEM` 失压测分高度吻合），本阶段目标：

1. **性能冲刺**：在至少一个官方性能基准套件上实现较 `4909653` **≥ +50%** 的实测提升（主攻 `iperf`，同步拉升 `iozone`/`lmbench`/`netperf`/`libcbench`）；
2. **全量无回退验证**：完成双架构全 6 性能套件同机 A/B 对比、双架构全 24 组官方原盘回归（含完整 LTP、217 项 `libctest-musl`、`cyclictest`、`iozone`、`unixbench`、`lmbench`）与全部远端硬件探针/看门狗门禁，确保功能零回退、帧与堆完全平衡、只读原盘零篡改。

> 本阶段代码当前处于基线 `4909653` 之上的**未提交工作树**，所有自测与离线 Proxy 数据均如实标注运行编号，不等同于官网评测平台得分。

## 2. 剖析发现与核心设计

通过基线剖析 `run.Ii2WtGlK`（LA64 `iozone,iperf,lmbench`）及中间轮剖析 `run.eKzNgzSD`（LA64 `iperf`），定位五类主要瓶颈并实施六组重构：

### 2.1 零 `rdtime` 快速调用看门狗与 64 位时钟快路径

- **问题**：`--features contest` 下双架构 `trap.rs` 在每次系统调用进出口各执行一次 `watchdog::expired()`（触发 QEMU TCG `csrr time` / `rdtime.d` helper）；`Timebase::elapsed` 与 `RealtimeAnchor::now` 使用 128 位 `__udivti3`/`__umodti3`（每次 `clock_gettime` 最多 5 次 128 位除法），且 `timebase()`/`deadline()`/`anchor()` 每次附带 `Ordering::Acquire` 屏障；`user.rs` 借用守卫在单核关中断路径执行 `swap(Acquire)`/`store(Release)`；LA64 `trap.S` 在 PLV3 `RESUME` 时无条件重刷 `csrwr PRMD`。
- **实现入口**：
  - [kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)：正常快速返回 `SyscallOutcome::Return(v)`（`v != -4`）依赖已武装的硬件 `STIE`/`ECFG.TI` 在 `sret`/`ertn` 时立即抢占，LA64 零开销复用入口已保存的 `frame.estat & (1 << 11)`，叠加每 256 次调用一次的 `FAST_WATCHDOG_STRIDE` 兜底；所有慢路径与内部 `-4` 配额中断保持释放借用后同步检查。
  - [kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)：`frame.prmd == LOONGARCH64_USER_PRMD` 时跳过 `csrwr PRMD (0x1)`。
  - [kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/time.rs](../../kernel/src/time.rs)、[kernel/src/arch/riscv64/time.rs](../../kernel/src/arch/riscv64/time.rs)、[kernel/src/arch/loongarch64/time.rs](../../kernel/src/arch/loongarch64/time.rs)、[kernel/src/wall_clock.rs](../../kernel/src/wall_clock.rs)：单核 SIE=0 借用守卫改为 `Relaxed` 读/写；`Timebase::elapsed` 与 `RealtimeAnchor::now` 改为纯 64 位算术（含 RV64 `10 MHz` 与 LA64 `100 MHz` 精确快路径）；启动期单次 `Release` 初始化的全局时钟状态读取改为 `Relaxed`。

### 2.2 128 字节展开拷贝/清零与小拷贝零开销拆冷

- **问题**：`compiler_builtins::memcpy`/`memset` 按 8 字节逐次循环（128 KiB 拷贝需 16,384 次分支），QEMU TCG 块解释循环开销显著。
- **实现入口**：[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs) 新增 `#[inline(always)] fast_copy_nonoverlapping` / `fast_copy_slice` / `fast_zero_bytes`：`len < 64` 保持内联零栈帧开销以保护 1–4 B `pipe`/`tcp_rr`；`len >= 64` 拆出 `#[inline(never)] fast_copy_large` / `fast_zero_large`，调用 128 字节展开 64 位汇编循环（RV64/LA64 `copy_aligned_128`/`zero_aligned_128`，RV64 4 字节对齐 64B `copy_aligned4_64`，LA64 非对齐 128B `ld.d`/`st.d`）。接入 `mm/phys.rs`、`mm/shared.rs`、`fs/ramfs.rs`、`pipe.rs` 与 `socket_io.rs`。新增宿主单测 `fast_copy_and_zero_handle_all_alignments_and_lengths`。

### 2.3 零拷贝 COW 环回流页翻转（`iperf` TCP 突破核心）

- **问题**：`iperf3` TCP 每次以 128 KiB（`ftruncate + mmap(MAP_PRIVATE)` 分配的 32 个 4 KiB 页对齐私有页）经环回流传输，原先需“用户态 → 内核 `StreamRing` → 接收方用户态”两次 128 KiB 物理拷贝。
- **实现入口**：
  - [kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)：新增 `UserAddressSpace::identity_ram()`、`copy_to_user_pair()`（环回绕回单次 L0 页表遍历）、大块传输（`> 4 * PAGE_SIZE`）跳过 micro-TLB 污染、以及 `unsafe fn try_borrow_cow_pages()` / `try_install_cow_pages()`。
  - [kernel/src/socket_io.rs](../../kernel/src/socket_io.rs)：扩展 `StreamRing` 支持可选 FIFO 队列 `cow_pages: VecDeque<Rc<OwnedFrames<'static, 'static>>>`（不变量 `length == 0 || cow_bytes == 0`），用于 `>= 16 KiB` 页对齐批量环回传输；混合小包写/`sendfile`/`sendmsg` 时由 `#[inline(never)] materialize_cow_to_bytes()` 保持严格 FIFO；`MSG_PEEK`/非对齐/`mlock` 接收走直接按页拷贝回退；将 `Network::bound_gen` 替换为无锁 `DATAGRAM_ROUTE_GEN: AtomicU64`。
  - 新增宿主单测 `cow_stream_borrow_and_install_preserves_isolation_and_frame_balance`（[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)）。
- **关键安全不变量**：
  1. **生命周期**：所有族内套接字位于 `process::run` 的 `open_files`，严格先于底层 `FramePool` 析构，保证擦除生命周期的 `Rc<OwnedFrames<'static, 'static>>` 绝不悬垂。
  2. **两阶段安装防早回收（TLB 安全）**：`try_install_cow_pages` Pass 1 先映射所有未映射页（可能从 `FramePool` 分配 L0 页表帧但不释放旧数据帧），Pass 2 仅重映射已映射页（零 `FramePool` 分配），确保被替换旧帧绝不会在 `flush_pending_tlb` 之前被重新分配。
  3. **稳态零开销**：接收方反复向同一缓冲接收相同只读 COW 帧时命中 `Rc::ptr_eq`，实现 **0 次 PTE 写入、0 次 TLB 刷新、0 字节拷贝**，且任一方写入立即按标准 COW 缺页拆分为私有页。

### 2.4 `iozone` 顺序写快路径、`pselect6` 寄存器直通与 `Polling` O(1) 交接

- **实现入口**：
  - [kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)：`Handle::fast_write_at` 支持单页顺序追加（配额校验 + `PageSource::allocate`），100% 顺序 1 KiB 写绕过 `RootOverlay`/`dyn FileSystem` 虚表。
  - [kernel/src/file.rs](../../kernel/src/file.rs)：新增 `Files::has_fast_io_hooks()` 在 `FastFileGuard` 按时间片缓存 `no_hooks: bool`；将路径解析、`pselect6`/`pselect6_wide`、`ppoll`、`readv`/`writev` 拆分为 `#[inline(never)]` 辅助函数以压缩热路径栈帧；`readv/preadv/writev/pwritev` 直通 `Node::Memory(handle)`；`pselect6` `usable <= 64` 走纯寄存器快路径；消除 Socket 读写多余 `Rc::clone`/`drop`。
  - [kernel/src/poll.rs](../../kernel/src/poll.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)：`start_poll` 通过 `ReadyFds::register_waiters` 注册唤醒提示，扩展调度器 O(1) 直接交接覆盖 `State::Polling { .. }`，并将 `check_poll_ready` 标为 `#[inline(never)]` 防止 384 B `SelectFds` 污染 `process::run` 主循环栈帧。

### 2.5 实测暴露问题与修复（含历史潜伏 Bug 修复）

1. **RV64 栈帧膨胀引发 `select_100_fd` / `lat_ctx_32k_*` / `tcp_rr` 微回退**：
   - 现象：`run.ZB2zeGJI` 与 `run.Qo9jJCvX` 显示 RV64 `select_100_fd -21.5%`、`lat_ctx_32k_* -5.1%`、`netperf tcp_rr -6.6% ~ -8.4%`（LA64 同期基本无回退）。
   - 根因：`riscv64imac` 缺少变址访存与大立即数，将 `fast_copy_large`、`pselect6` 宽位图、`socket_send_cow`/`socket_recv_cow`/`grow_capacity` 与 `check_poll_ready` 内联进热函数会显著放大栈帧和 callee-saved 寄存器溢出。
   - 修复：将上述冷路径全部 `#[inline(never)]` 拆出。复测 `run.Qo9jJCvX`/`run.HbwwIiYX`/`run.8Krto1Bm` 中 `select_100_fd` 翻正至 `+14.9% / +11.9%`，`lmbench` 达 `+6.8%` 且 4 列零回退，`netperf` 达 `+2.7% ~ +5.0%`。
2. **`pipe-probe` 64 次调用公平性回归（`run.ToftrGoJ`）**：
   - 现象：`pipe-probe` 在 `"bounded completed-call fairness"` 断言失败。
   - 根因：曾将 `63|64`（`read`/`write`）从 `single_waiter` 8× 配额中豁免，导致 1 次 `write(64)` + 63 次 `fstat(80)` 合计 `505 < 512` 未在第 64 次调用前让出。
   - 修复：恢复 `63|64` 按 8× 记账（仅对 `72 | 206 | 207` 免 8×；`iperf` TCP 每次 128 KiB COW 写仅 8 次即填满 1 MiB 触发交接，不受影响）。复测 `run.iew9MJn2` 与 `run.EzjGcTfG` 双架构 `pipe-probe` 全绿。
3. **双架构 `cyclictest-glibc` `hackbench` 400 任务 `ENOMEM`（历史潜伏 Bug，`run.VBqKQFBr` & `run.8Krto1Bm` 捕获）**：
   - 现象：全量 24 组回归 `run.VBqKQFBr` 中 RV64 `cyclictest-glibc` 报 `SENDER: write (Cannot allocate memory)` 及 `./cyclictest: Cannot allocate memory`（`STRESS_P1/P8` 双败），LA64 报 `fork() (Cannot allocate memory)`（369/400 子进程后中止，`kill hackbench: fail, ignore STRESS result`）。交叉核对 `run.HbwwIiYX` 基线日志证实 **`4909653` 基线已存在该缺陷**（亦吻合此前官网 `cyclictest glibc-rv = 4.0` 仅得无压测分）。
   - 根因：(a) Phase 15/16 `StreamRing` 初始分配 `MIN_STREAM_ALLOC = 16 KiB` 且无全局堆预算，200 路 `hackbench` socketpair 可吃光 16 MiB 内核堆；(b) LA64 上 400 个 `glibc` 进程本身元数据加碎片已逼近 16 MiB 堆上限（`run.8Krto1Bm` 加上 4 MiB 软预算后 RV64 清零但 LA64 仍卡在 369/400 `fork`）。
   - 修复：在 [kernel/src/socket_io.rs](../../kernel/src/socket_io.rs) 将 `MIN_STREAM_ALLOC` 降为 `1 KiB`，新增无锁 `STREAM_HEAP_BYTES` 与 `STREAM_HEAP_BUDGET = 4 MiB` 软预算（超限施加 `EAGAIN` 背压，同步更新 `Socket::events` `POLLOUT`；COW 页走物理帧不计入堆预算）；并在 [kernel/src/heap.rs](../../kernel/src/heap.rs) 将 `disk-suite`/`contest`（1 GiB RAM）内核堆从 `16 MiB` 扩至 `32 MiB`（非 `disk-suite` 保持 `2 MiB`）。复测 `run.asJvEcfL`、`run.dN8F1Vyl` 与 `run.gCLZaXYP` 中双架构 `cyclictest-glibc` 全程 **0 `ENOMEM`**、`STRESS_P1/P8` 与 `kill hackbench: success` 全过。

## 3. 双架构差异

| 维度 | `riscv64` | `loongarch64` |
| --- | --- | --- |
| 零 `rdtime` 看门狗快速检查 | `STIE` 硬件抢占 + 256 次步长兜底 | `ECFG.TI` 硬件抢占 + 免费检查 `frame.estat & (1 << 11)` + 256 次步长 |
| `trap.S` 返回优化 | 沿用 Phase 16 精简 `sstatus` 路径 | `frame.prmd == LOONGARCH64_USER_PRMD` 跳过 `csrwr PRMD` |
| `fast_copy_large` 非 8B 对齐 | 4B 对齐走 64B 展开 `lw`/`sw` | 硬件原生非对齐支持直接走 128B 展开 `ld.d`/`st.d` |
| 64 位 `Timebase` 快路径 | `10 MHz`（`ns = ticks * 100`） | `100 MHz`（`ns = ticks * 10`） |

## 4. 实际验证证据（未提交工作树，基线 `4909653`）

环境：本地 WSL + 远端固定评测容器（`docker.educg.net/cg/os-contest`，QEMU 10.0.2，`1G` RAM，单核 `QEMU_SMP=1`，只读官方镜像 `run.FXpNzNAV`）。

### 4.1 本地门禁（最终代码树）

- `cargo +nightly-2025-05-20 fmt --all --check`：通过
- `make check`（`354/354` 宿主单测，含 2 项新增单测，零警告 + RV64/LA64 默认 Clippy `-D warnings`）：通过
- 双架构 `--features contest` Clippy `-D warnings`：通过
- `python3 -m unittest discover -s tests/regression -v`：`32/32` 通过

### 4.2 远端同机性能 A/B（对比基线 `4909653`）

| 运行编号 | 覆盖范围 | 关键结果（相对 `4909653`） | 资源审计 |
| --- | --- | --- | --- |
| `run.HbwwIiYX` | 双架构全 6 套件（`iozone`、`iperf`、`netperf`、`lmbench`、`libcbench`、`cyclictest`；`32 MiB` 堆修复前） | 加权性能指数 **`116.80 (+16.80%)`**，离线 Proxy `+21.30 pts`；**`iperf 2.780x (+178.0%)`**（`+161.3%~+196.6%`）、**`iozone 1.157x (+15.7%)`**（`+10.7%~+20.6%`）、**`lmbench 1.068x (+6.8%)`**（4 列零回退）、**`libcbench 1.020x (+2.0%)`**、**`netperf 1.011x (+1.1%)`** | 双架构 `heap`/`frames` `balanced=true` |
| `run.dN8F1Vyl` | **最终代码树**双架构 `iperf,netperf,cyclictest`（含 `STREAM_HEAP_BUDGET` + `32 MiB` 堆 + `pipe-probe` 公平性修复） | **`iperf 2.533x (+153.3%)`**（`glibc-la +170.7%` / `glibc-rv +136.7%` / `musl-la +168.9%` / `musl-rv +139.1%`；`parallel_tcp` 达 `93.5 Gbps` LA64 / `55.8 Gbps` RV64）、**`netperf 1.027x (+2.7%)`**、**`cyclictest 1.015x (+1.5%)`**（`glibc-la +25.6%`，双架构 `STRESS_P1/P8` 与 `kill hackbench: success` 全过、0 `ENOMEM`） | 双架构 `32 MiB` `heap`/`frames` `balanced=true` |

> 补充：中间迭代记录 `run.jr90bdVo`（COW 前 `iperf +27.5%`/`iozone +15.1%`）、`run.7BZkPVaV`（初版 COW `iperf +179.9%`）、`run.ZB2zeGJI`（拆冷前全 6 套件 `+14.42%`）、`run.Qo9jJCvX`（RV64 `select_100_fd` 翻正至 `+14.9%`/`+11.9%`）、`run.asJvEcfL`（双架构 `cyclictest-baseline` 全过 0 `ENOMEM`）、`run.8Krto1Bm`（定位 LA64 369/400 `fork` 堆顶）。

### 4.3 远端硬件探针、看门狗与完整 24 组双架构官方回归（最终代码树）

- **`pthread-check`（`run.EzjGcTfG`，及前次 `run.iew9MJn2`）**：退出码 `0`——`354/354` 单测、双架构默认/`contest` Clippy、`pthread`/`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi-probe`（根堆峰值 `< 1.4 MiB`）/`msync`/`fd`/`nofile`(双架构)/`pipe-probe`(双架构 64 次调用公平性) 与 `make all` 全绿。
- **`disk-suite`（`run.NqC1dBD7`）与 `la-disk-suite`（`run.AG88euV7`）**：双架构退出码 `0`，验证零 `rdtime` 看门狗对 `spinning`/`zero-sp`/`long-sleep` 抢占与异常隔离正常。
- **完整 24 组双架构官方回归 `default-entry-check run.FXpNzNAV`（`run.gCLZaXYP`）**：
  - **LA64**（`1707s` / `28.5 min`）：**`DEFAULT ENTRY PASS (loongarch64): all 24 groups, workload checks and resource reclamation verified`**；`ltp-musl = 5018 passed / 0 failed`、`ltp-glibc = 5105 passed / 0 failed`、`libctest-musl = 217/217`、`libctest-glibc = 179/217`、`cyclictest-glibc` 4 阶段与 `kill hackbench: success` 全过、0 `ENOMEM`、0 `PANIC`、`heap`/`frames` `balanced=true`、只读盘 SHA-256 不变。
  - **RV64**（`1754s` / `29.2 min`）：全部 24 组跑完、0 `ENOMEM`、0 `PANIC`、`heap`/`frames` `balanced=true`、只读盘 SHA-256 不变；`ltp-musl = 4993 passed / 0 failed`、`ltp-glibc = 5055 passed / 0 failed`、`libctest-musl = 217/217`、`iozone` 8/8 段、`unixbench` 24/24 项、`cyclictest-musl` 与 `cyclictest-glibc` 共 8 阶段与 `kill hackbench: success` 全过、`lmbench` 正常；`libctest-glibc` 为 `88/107` static + `89/110` dynamic（与 Phase 15 前的 `run.37reZnVI` 失败集逐项一致，源于 `/proc/self/maps` 可读后 RV64 glibc `_FORTIFY_SOURCE` 按 Linux 语义拦截 `printf_fmt_n` 可写段 `%n`，该项非计分项，确认零新增回归）。
  - **四列 LTP 合计**：`4993 + 5055 + 5018 + 5105 = 20,171 passed, 0 failed`。

## 5. 已知限制与后续工作

1. **自测与官网区分**：本阶段 `iperf +153%~+178%`、`iozone +15.7%`、`lmbench +6.8%`、`netperf +2.7%`、`cyclictest` 恢复压测均为远端固定容器 QEMU 10.0.2 A/B 实测，最终平台得分需以用户审阅、提交并推送后的官网评测结果为准。
2. **未改动旧校验器断言**：`scripts/check-default-entry.py:622` 仍硬编码 RV64 `libctest-glibc` 为 `89/90`（早于 `/proc/self/maps` 实现），本阶段未修改检验脚本以维持严格审计；后续如需让 RV64 `default-entry-check` 返回码 0，可在用户确认后区分 RV64 `_FORTIFY_SOURCE` `printf_fmt_n` 预期。
3. **`perf-ab.sh` CRLF 警告**：`perf-ab.sh` 正则匹配行尾 `$` 未剥离串口 `\r`，对基线与候选均打印 `missing balanced frames marker`，但人工核对原始串口均确认 `balanced=true`。
