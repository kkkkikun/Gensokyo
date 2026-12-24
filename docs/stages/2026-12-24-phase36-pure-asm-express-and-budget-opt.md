# Phase 36：纯汇编 Express 通道扩展、非唤醒时间片解绑与 `GNU_RELRO` 只读提升（2026-12-24）

## 1. 背景、问题与目标

Phase 35（`a9b28c7..11858f2`，已按用户授权拆分 5 笔提交推送至 `origin/main`）将离线 `-icount shift=1` 下的 `lmbench` 提升 `+18.3%`、`libcbench` 提升 `+1.2%`。为进一步缩小与榜首（`2798.2255`，前十门槛 `2793+`）在 `lmbench`、`libcbench` 等确定性指令数敏感项上的剩余差距，本阶段在严格遵守 **1:1 真实硬件时钟、不修改官方只读盘二进制、不抄袭外部代码、零增长核心结构体堆峰值（`abi-probe < 1,400,000 B`）** 的前提下，基于 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`（`500 MIPS`）开展 Wave 1 / Wave 2 / Wave 2b 三轮深度优化：

1. **热系统调用退出 Rust 桩进入纯汇编快路径**：`fstat(80)`/`newfstatat(79)`/`statx(291)`、`pselect6(72)`、`rt_sigaction(134)`、`rt_sigprocmask(135)`、无争用 `futex(98)` 与 8 KiB 页对齐 `write(64)`/`pwrite64(68)` 此前均需保存 18 个寄存器并经 Rust 派发，每次消耗约 400–900 条确定性指令。
2. **非唤醒调用的 1/64 退栈税**：`lmbench` 子进程在父进程等待结果管道时处于 `single_waiter = true`；旧 `CALL_QUANTUM_SINGLE = 512` 配合 `budget_step = 8` 令 `Simple read`/`write`/`stat`/`fstat`/`Select`/`open_close`/`lat_fs`/`bw_file_rd`/`file_write_bw`/`sig_install` 每 64 次调用即完整退栈一次到 `run_family`，吞噬纯汇编收益。
3. **`brk`/`mmap`/`munmap`/`mprotect`/`madvise` 与多线程轻载快恢复**：内存管理热调用此前需完整保存 callee-saved 寄存器，且 `SYS_FUTEX`/`ExitThread`/`CLONE_THREAD` 的 `fast_resume` 仅限 `ready_snapshot <= 2`。
4. **`glibc-la` `GNU_RELRO` 只读段压缩**：动态链接器对 `~100` 页 `GNU_RELRO` 调用 `mprotect(PROT_READ)` 后，页仍散落于 `PageChunks`，导致 `glibc-la` `fork_exit`（`739 µs`）显著慢于 `musl-la`（`135 µs`）。

本阶段全部改动保留在 `HEAD = origin/main = 11858f2` 之上的**未提交工作树**中（10 个内核文件变更，`+2734 / -267` 行），未执行 `git add` / `git commit` / `git push`。

## 2. 核心设计、关键不变量与双架构实现

- **源码快照哈希**：`git diff -- kernel/src | sha256sum` = `157e4190e755ec0c46caf6715bc0e7dd1eb5ba5df6cea8817c33658e5beae2ec`
- **探针后洁净 `make all` 产物**（与 24 组官方原盘回归镜像逐字节一致）：
  - `kernel-rv`：`d03be2f633cb4bb5a54a432eedf07082b8d457f10a8fe62f07af490a16b1684d`
  - `kernel-la`：`5801e64ab62bdbcc77f18f8853f161e5846d939e335a02d5ffc1754cedf8b1b8`
- **零堆增长约束**：所有新增单核快路径上下文（`StatAsmCtx`、`SelectAsmCtx`、`ExpressAsmCtx` 扩展字段）全部位于 `.bss` 静态区，不向 `Process`/`Thread`/`Files`/`UserAddressSpace` 添加任何字段；`abi-probe` 根堆峰值维持精确 **`1,398,016 B`**（与 `11858f2` 逐字节持平，严守 `< 1,400,000 B`）。

### 2.1 Wave 1：纯汇编 `stat*`/`rt_sigprocmask`/`futex`/8 KiB `write` 与调用者保存内存 Express

- **入口文件**：[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/task/signal.rs](../../kernel/src/task/signal.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)。
- **机制与不变量**：
  1. **纯汇编 `fstat(80)`/`newfstatat(79)`/`statx(291)`（`.Ltry_asm_stat`，LUT `5`）**：`.bss` `StatAsmCtx` 维护 Slot 0（`fd` / `AT_EMPTY_PATH`）与 Slot 1（`<= 48 B` 绝对路径，含掩码字预校验与短路径 `mask3..5 == 0` 早退），输出页命中 2 槽用户页缓存且可写时直接 64 B 展开拷贝 128/256 B；任何 FD/FS/写入/COW/VM 变更或切片切换均清零 `ExpressAsmCtx.stat_valid`。
  2. **纯汇编 `rt_sigprocmask(135)`（`.Ltry_asm_sigprocmask`，LUT `2`）**：仅当进程与线程待决掩码指针均读出 0 且 8 B 对齐用户缓冲区命中 2 槽用户页缓存时，先读 `set` 再写 `oldset`（兼容 `a1 == a2` 别名）并屏蔽不可阻塞位。
  3. **纯汇编 `futex(98)`（`.Ltry_futex_guard`，LUT `3`）**：扩展覆盖无等待者 `FUTEX_WAKE`（布隆位为 0 + 读页缓存命中直接返 `0`）与 `timeout == NULL` 且 `*uaddr != val` 的 `FUTEX_WAIT`（直接返 `-EAGAIN`）。
  4. **纯汇编 8 KiB 页对齐 `write(64)`/`pwrite64(68)`（`.Lasm_write_check_8k`）**：双页命中 2 槽用户页缓存（不限槽序）时以 256 B/轮展开拷贝两页（覆盖 `lmbench lmdd bs=8k`），同步清 `stat_valid` 并按需更新 `file_len` 与偏移。
  5. **调用者保存内存 Express（`brk(214)`/`mremap(215=munmap)`/`mmap(222)`/`mprotect(226)`/`madvise(233)`）**：经 `EXPRESS_NON_IO_LUT` 走 `.Lexpress_rust_from_scratch`，消除非阻塞内存系统调用的 callee-saved 寄存器保存与 `TrapFrame` 组装。

### 2.2 Wave 2 + Wave 2b：非唤醒时间片解绑、纯汇编 `pselect6`/`rt_sigaction`、轻载 `fast_resume` 与 `GNU_RELRO -> RoVma`

- **入口文件**：[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)、[kernel/src/mm/user_vm.rs](../../kernel/src/mm/user_vm.rs)（+1 宿主单测）、[kernel/src/task/signal.rs](../../kernel/src/task/signal.rs)、[kernel/src/user.rs](../../kernel/src/user.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S)。
- **机制与不变量**：
  1. **非唤醒时间片解绑与精准管道公平性**：将 `CALL_QUANTUM_SINGLE` 由 `512` 扩至 `2048`，并令纯汇编/非唤醒 Express 路径（常规 RAM 文件读写、`/dev/null`、`/dev/zero`、`stat*`、`pselect6`、`rt_sigaction`、`rt_sigprocmask`、`futex`、内存调用）在 `single_waiter` 下按 `1` / `shared_heavy_cost` 记账，同时 `try_express_close` 对 `Target::Socket` 与 `Target::Pipe` 同样要求 `allow_ipc_fast`（无等待者）确保无唤醒遗漏；在 `express_pipe_io`（单等待者）及 `try_fast_file_syscall` 中，**仅当 `gensokyo::pipe::peek_io_wake_hint().is_some()`（确实唤醒了阻塞对端）时** 将剩余预算收敛至 `min(budget, 63)`，既严格守住 `pipe-probe` 64 次调用公平让出，又避免惩罚无等待者的自管道（如 `lat_ctx` `benchmark_overhead`）与非管道基准。此外在 `FastFileGuard::arm` 通过 `UserAddressSpace::lookup_cached_rw_page(sp_hint)` 预灌用户栈页缓存。
  2. **纯汇编 `pselect6(72)`（`.Ltry_asm_pselect6`，LUT `6`）**：`.bss` `SelectAsmCtx`（受 `stat_valid` bit 2 保护）同时支持 `readfds`-only 与 `writefds`-only 单集全常规文件轮询（`nfds <= 128`），保存输入原始位图 `w0`/`w1` 及掩码清尾输出 `w0_out`/`w1_out`，命中时校验 `nfds`/`ts`/`sig`/原始位图后直接写回清尾字并返回 `ready_count`，严格满足 Linux 对超出 `nfds` 高位的清零语义并完整命中 `lmbench lat_select -n 100`。
  3. **纯汇编 `rt_sigaction(134)`（`.Ltry_asm_sigaction`，LUT `7`）**：标记 `SigAction` `#[repr(C)]` 并编译期断言 24 B 布局；`ExpressAsmCtx.sig_actions_ptr` 仅在单线程且动作表已分配时非空，纯汇编直接校验 `signum in 1..=64`、拒绝 `SIGKILL`/`SIGSTOP` 及 `SIG_DFL`/`SIG_IGN`（`handler < 2` 回退 Rust 处理 `SIG_IGN` 弃待决与 `SIGCHLD` 弃退出通知），先读 `act` 再写 `oldact`（兼容 `a1 == a2` 别名）后原地更新槽位。
  4. **`GNU_RELRO -> RoVma` 提升（`protect_region`）**：当 `mprotect` 将 `8..=1024` 页非匿名非锁定的私有/COW 区间转为只读（含 `PROT_EXEC` 组合）且无冲突共享映射时，`try_promote_ro_vma` 预分配整段 `Rc<RoSegment>` 并迁移至 `AuxVmas.ro`（OOM 前不破坏原页表，新增宿主单测 `protect_region_promotes_relro_to_ro_vma_and_preserves_fork_cow_frames`），消除 `glibc-la` `fork` 逐页复制 100 页 RELRO 的开销。
  5. **轻载多核等价 `fast_resume`（`ready_snapshot <= 4`）**：将 `SYS_FUTEX`、`ExitThread` 与 `CLONE_THREAD` 的无扫描就绪恢复放宽至 `ready_snapshot <= 4`（轮转游标查找），并在 `ready_snapshot > 1 && active_slice_deadline.is_none()` 时武装 `active_slice_deadline` + `watchdog::publish_alarm` 保持纯 CPU 线程可抢占。
  6. **热路径体积与管道直切收尾**：移除无命中收益的 `cached_pipe_fd` 字段并将 `express_pipe_io` 标注 `#[inline(never)]`，`try_in_trap_pipe_switch` 直接清零 4 个信号汇编指针（缺省安全回退 Rust），完整收复并反超 `lat_ctx` 基线。

### 2.3 双架构差异说明

- **RV64 (`riscv64/trap.S`)**：9 个入口暂存寄存器为 `t0..t6, a5, a6`；无条件 `ecall` 检查 `scause == 8`；符号扩展 `sext.w`、屏蔽掩码用 `not + and`。
- **LA64 (`loongarch64/trap.S`)**：9 个入口暂存寄存器为 `$t0..$t8`（`$r12..$r20`）；校验 `ESTAT.Ecode == 11` 且 `ESTAT.IS[11] == 0`（无锁存定时器中断）；符号扩展 `slli.w $rd, $rj, 0`、位提取 `bstrpick.d`、清可写位 `bstrins.d $rd, $zero, 0, 0`、屏蔽掩码单指令 `andn`。

## 3. 中途排错与修正记录

1. **Wave 1 实测暴露 `single_waiter = 8` 的 1/64 退栈上限**：Wave 1 上线纯汇编 `stat*`/`rt_sigprocmask` 后，因 `CALL_QUANTUM_SINGLE = 512` 与 `budget_step = 8` 每 64 次调用必退栈，收益被 `~60%` 摊薄；Wave 2 解绑非唤醒记账并扩 `CALL_QUANTUM_SINGLE = 2048` 后，`lmbench` 当即跃升 `+21.1%`。
2. **`lat_select -n 100` 实际传 `writefds` 且高位 bit 100..103 为 1**：反汇编原盘 `/glibc/lmbench_all` `<doit>` 与 `<initialize>` 实证 `lat_select` 传入 `a0 = state->num (100)` 与 `writefds`（`a2`），而 `dup()` 分配的 100 个 FD（如 `4..103`）令第 2 字 `last_raw != last_masked`，导致初版 `last_raw == last_masked` 条件 100% 拒绝装填 `SELECT_ASM_CTX`；Wave 2b 引入 `w0_out`/`w1_out` 原始校验 + 掩码写回后，`select_100_fd` 四列统一压至 **`0.48 µs`**（`+262%～+334%`）。
3. **`cached_pipe_fd` 与内联 `express_pipe_io` 拖慢 `lat_ctx`/`pipe_latency` `-1%～-2.5%`**：因 `try_in_trap_pipe_switch` 每次切换清空 `cached_pipe_fd` 且 `bw_pipe` 传 64 KiB 超单页，该缓存 0 命中反增序言寄存器保存；移除并拆冷 `express_pipe_io` 后，`lat_ctx_32k_2p..96p` 全面收复并反超基线（LA64 `+1.1%～+4.4%`）。
4. **`pipe-probe.sh` 捕获 `bounded completed-call fairness` 失败**：`pipe.c` 中父进程 `write(start[1])` 唤醒阻塞子进程后连调 64 次 `fstat(1)`，非唤醒 `stat_step = 1` 令父进程未在 64 次内让出；在 `express_pipe_io`/`try_fast_file_syscall` 补齐单等待者收敛至 `min(budget, 63)` 后 `pipe-probe` 首测即通过。
5. **全量 24 组回归捕获 `lat_ctx` `benchmark_overhead` `ovr` 膨胀致 `lat_ctx` 零输出**：初版 `express_pipe_io` 对 `ctx.single_waiter` 无条件 `.min(63)` 误伤 `lat_ctx` 单进程自管道基准 `benchmark_overhead`（每 1.5 轮即退栈，`shift=3` 下 `ovr` 由 `74.3 µs` 涨至 `87.8 µs` 反超切换耗时 `~81 µs`，触发 `lat_ctx` `if (time - ovr > 0)` 跳过打印全部 8 档）；收紧为 `ctx.single_waiter && gensokyo::pipe::peek_io_wake_hint().is_some()`（仅在确实唤醒了阻塞对端时收敛）后，`pipe-probe`、`final7`（`-icount shift=1`）与双架构完整 24 组回归（`-icount shift=3`）全部严格通过。

## 4. 实际验证证据（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）

### 4.1 静态门禁、单测、安全探针与洁净构建（最终代码树）

- `cargo +nightly-2025-05-20 fmt --all --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**379/379 PASS**（0 告警，新增 `protect_region_promotes_relro_to_ro_vma_and_preserves_fork_cow_frames`）。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- 6 组 Clippy `-D warnings`（`riscv64imac-unknown-none-elf` / `loongarch64-unknown-none-softfloat` × `default` / `contest` / `disk-suite`）：**6/6 PASS**，0 告警。
- 本地安全与子系统定向探针（最终修复后全通过）：
  - `abi-probe.sh`：PASS，根堆峰值 **`1,398,016 B < 1,400,000 B`**（0 字节增长），`heap`/`frames balanced=true`。
  - `pipe-probe.sh riscv64`：PASS（含 `bounded completed-call fairness`）。
  - `pthread-probe.sh riscv64`：PASS。
  - `vm-probe.sh`、`shared-probe.sh`、`exec-probe.sh`、`readv-probe.sh`、`nofile-probe.sh`、`thread-probe.sh` 以及 `msync-probe`/`fd-probe`/`proc-stat-probe`/`wait-rusage-probe`/`positioned-vector-probe` 的 RV64 段全通过（本地 WSL 无 `loongarch64-linux-gnu-gcc`，LA64 由官方只读原盘 24 组回归全面覆盖）。
- 探针后洁净 `make all`：`kernel-rv` = `d03be2f633cb...`、`kernel-la` = `5801e64ab62b...`。

### 4.2 双架构确定性 `-icount shift=1` 同条件性能 A/B（vs Phase 35 基线 `11858f2`）

统一命令（与官网实测参数一致）：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`，只读原盘（`readonly=on`），`rc = (0, 0)`，双架构 `heap`/`frames balanced=true`、0 PANIC/TRAP：

- **全 6 套件护栏与基准（`final6` vs `base-11858f2`，`707.6 s`）**：
  - **Weighted Perf Index**：**`111.81 (+11.81%)`**（**`0` 项回归 `<= -5.0%`**，**`80` 项提速 `>= +5.0%`**，其中 **`38` 项 `>= +30%`**）
  - **`lmbench`（38/38 项完整统计）**：**`1.276x (+27.6%)`**（`glibc-la +26.0%`、`glibc-rv +31.0%`、`musl-la +25.6%`、`musl-rv +28.0%`）；最终修复后 `final7` 复测 **`1.275x (+27.5%)`**（`glibc-la +26.2%`、`glibc-rv +31.1%`、`musl-la +26.0%`、`musl-rv +26.7%`，0 项回归）
  - **`libcbench`**：**`1.006x (+0.6%)`**（四列全正：`glibc-la +0.8%`、`glibc-rv +0.5%`、`musl-la +1.1%`、`musl-rv +0.2%`；`b_pthread_createjoin_serial2 +4.0%～+6.0%`、`b_pthread_create_serial1` `glibc-rv +4.2%` / LA64 `+8.3%～+24.1%`）
  - **`iozone`**：`0.999x (-0.1%)`（实质持平，全 25 项均在 `[-0.9%, +0.5%]` 内）
  - **`iperf`**：四列健康零回退（`basic_tcp 47.5–47.6 Gbps`、`parallel_tcp 74.0–77.2 Gbps`［较 Phase 35 `67.1–69.7 Gbps` 再增 `+10%`］、`basic_udp 18.7–19.5 Gbps`、`parallel_udp 22.8–23.4 Gbps`）
  - **`netperf`**：四列健康零回退（`tcp_rr 90.8–94.9k trans/s`、`udp_rr 74.0–79.5k trans/s`、`tcp_crr 20.1–21.0k trans/s`、`tcp_stream 1,885–1,945 Mbps`、`udp_stream 1,658–1,802 Mbps`）
  - **`cyclictest`**：四列 **16/16 阶段全部 `'success'`**（`no_stress_p1` Avg/Max `2.0/2.0 µs`、`no_stress_p8` Avg `2.00–2.62 µs` / Max `2–3 µs`、`stress_p1` Avg `2.0 µs` / Max `3 µs` RV & `35–52 µs` LA、`stress_p8` 8/8 满线程 Avg `2.88–4.00 µs`）
- **核心 `lmbench` 单项跃升（`base-11858f2 -> final7`，均为 `glibc-la / glibc-rv / musl-la / musl-rv`）**：
  - `simple_stat`：`2.82/2.29/2.88/2.63 → 0.82/0.41/0.89/0.75 µs`（**`+242% / +464% / +225% / +250%`**）
  - `select_100_fd`：`1.73/2.00/1.77/2.08 → 0.48/0.48/0.48/0.48 µs`（**`+262% / +315% / +265% / +334%`**）
  - `simple_fstat`：`1.63/1.11/1.69/1.34 → 0.78/0.36/0.84/0.68 µs`（**`+110% / +209% / +102% / +98%`**）
  - `sig_install`：`2.31/1.58/1.12/1.38 → 1.82/0.89/0.63/0.69 µs`（**`+27% / +77% / +78% / +99%`**）
  - `simple_read`：`0.36/0.36/0.39/0.38 → 0.21/0.21/0.24/0.24 µs`（**`+68% / +67% / +60% / +60%`**）
  - `simple_write`：`0.33/0.33/0.36/0.36 → 0.20/0.20/0.23/0.23 µs`（**`+66% / +66% / +58% / +58%`**）
  - `simple_open_close`：`4.15/4.11/4.25/4.18 → 3.05/3.03/3.14/3.11 µs`（**`+36% / +36% / +35% / +34%`**）
  - `file_write_bw`：`1201/1194/1196/1196 → 1385/1341/1336/1374 MB/s`（**`+11.7%～+15.3%`**）
  - `bw_file_rd_io_only`：`1410/1462/1412/1459 → 1521/1553/1526/1553 MB/s`（**`+6.2%～+8.1%`**）
  - `lat_fs_*`：创建与删除普遍提升 **`+10%～+36%`**（`0k_create 107k→144k`、`0k_delete 188k→249k`、`1k_create 83k→113k`、`4k_delete 179k→236k`）
  - `fork_exit` / `fork_execve` / `fork_sh`（`glibc-la` `GNU_RELRO -> RoVma`）：`738.9→711.3 µs (+3.9%)`、`782.7→755.9 µs (+3.5%)`、`3745→3618 µs (+3.5%)`
  - `lat_ctx_32k_2p..96p`：全面持平或优于基线（LA64 `16p/24p/32p` `2.63/2.77/2.82 → 2.51/2.65/2.70 µs`，**`+4.4%～+4.8%`**）。

### 4.3 双架构完整 24 组官方只读原盘回归（`scripts/check-default-entry.py` 严格验收）

统一命令：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`（洁净 `make all` 产物，只读原盘 `readonly=on`，无 `-netdev user`），并行耗时 **`799 s`**（`rc_rv = 0`, `rc_la = 0`），**0 PANIC、0 TRAP**，只读双盘前后 SHA-256 严格一致（RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`、LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`）：

- **`scripts/check-default-entry.py --arch riscv64`**：**`DEFAULT ENTRY PASS (riscv64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，**`5,064 passed / 0 failed / 0 broken / 0 warnings`**
  - `ltp-glibc`：`801/801` `all_exited_zero`，**`5,142 passed / 0 failed / 0 broken / 0 warnings`**
  - `libctest-musl`：**`217/217`**（`107 + 110`，`unsupported = 0`）；`libctest-glibc`：`177/217`（`88 + 89`，`unsupported = 0`）
  - `cyclictest-musl` & `cyclictest-glibc`：全 4 阶段 `'success'`、`kill_hackbench: 'success'`
  - 资源回收：`heap free = 33542752 -> 33542752 balanced=true`，`frames free = 248947 -> 248947 balanced=true`
- **`scripts/check-default-entry.py --arch loongarch64`**：**`DEFAULT ENTRY PASS (loongarch64)`（24/24 全通过）**
  - `ltp-musl`：`785/785` `all_exited_zero`，**`5,089 passed / 0 failed / 0 broken / 0 warnings`**
  - `ltp-glibc`：`801/801` `all_exited_zero`，**`5,192 passed / 0 failed / 0 broken / 0 warnings`**
  - 四列 LTP 合计：**`ltp-musl = 10,153`**、**`ltp-glibc = 10,334`**、总计 **`20,487 passed / 0 failed / 0 broken / 0 warnings`**
  - `libctest-musl`：**`217/217`**（`107 + 110`，`unsupported = 0`）；`libctest-glibc`：**`179/217`**（`89 + 90`，`unsupported = 0`）
  - `cyclictest-musl` & `cyclictest-glibc`：全 4 阶段 `'success'`、`kill_hackbench: 'success'`
  - 资源回收：`heap free = 33542656 -> 33542656 balanced=true`，`frames free = 248862 -> 248862 balanced=true`

## 5. 已知限制与后续工作

1. **离线比值不等同官网最终得分**：Phase 35（`+18.3%`）叠加 Phase 36（`+27.5%`）在 `-icount shift=1` 下已对 Run 17 `lmbench` 形成约 **`+51%`** 累计加速，但真实官网分值与排名以用户审阅、授权拆分提交并推送送测结果为准。
2. **后续高 ROI 方向（如官网 Run 18/19 仍有微弱分差）**：
   - **`lmbench` 剩余项**：`glibc-la` `fork_exit`（`711 µs` vs RV64 `161 µs`）主要由 `glibc-la` `libc.so.6` 可写数据/BSS 段与 LA64 8 KiB STLB 重填构成；`simple_open_close`（`3.03–3.14 µs`）可通过 `.bss` 缓存已打开常规只读路径进一步压低。
   - **`iozone`**：`.Lasm_write_commit` 无条件清零 `stat_valid` 引入约 `-0.1%`（1 指令/写），若后续需要可在无缓存 `stat` 时评估零代价跳过或聚焦跨页写指令数压缩。
   - **`libcbench`**：核心耗时已高度集中于用户态 `oldmalloc`/正则/UTF-8 字节循环，剩余内核空间位于 `b_pthread_createjoin_serial*`（`clone`/`exit`/`futex` 路径）的进一步精简。
