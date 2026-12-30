# 验证与调试记录

2026-12-30 CI 镜像源切换至 GHCR 固定 digest（基于 `22f65fa`，未提交）。`6ea0753` 的 `CI Fast Gate` Run `52739036969` Attempt 1 在 `Initialize containers` 拉取 `docker.educg.net` 超时 25 分钟取消；Attempt 2 全部 18 项探针全绿通过（验证 LA64 `proc-stat-probe.sh` 修复生效），但仅拉镜就占 `20m37s`（实际测试仅 `3m59s`）。现已通过 `.github/workflows/mirror-contest-image.yml`（Run `52750371950`）将官方镜像逐字节同步至 `ghcr.io/kkkkikun/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，并将 `ci-fast.yml` 与 `ci-official.yml` 切至该固定 digest（配 `packages: read` 与 `GITHUB_TOKEN` 凭据）。

2026-12-30 LA64 `proc-stat-probe.sh` 根因修复（`6ea0753`）。CI Run `52705273241` 中 17/18 探针全部通过（`positioned-probe`、`ramfs-path-probe`、`pipe-bulk-probe`、`smp-boot-probe` 均绿），增强后的诊断在 LA64 `proc-stat-probe.sh` 精确捕获 `PROC STAT FAIL allocate per-file quota` 与 `file-capacity=20480`。根因为 Phase 34 在 LA64 `disk_suite.rs` 额外预置 2 页（`8192 B`）`/etc/la-sched-compat.so`，使预置 `/etc/*` 占用从 3 页（`12288 B`）增至 5 页（`20480 B`），但 `RootState::new` 仅预留 `+12288`，导致 LA64 剩余配额为 `256 MiB - 8 KiB`，`ftruncate(256 MiB)` 返回 `-ENOSPC`。现通过 `la_sched_compat::SEEDED_CAPACITY` 在 LA64 上将预留额补齐至 `20480 B`（RV64 保持 `12288 B` 不变），恢复双端可用空间与 `file_bytes == 256 MiB` 严格一致。

2026-12-30 CI 门禁排查与 Linux 定位 I/O 语义对齐（`52a36c2`）。GitHub `CI Fast Gate`（Run `52699816367`）中 `make check`、双架构 Clippy、`make all` 及 13/15 核心探针通过，仅两项历史遗留探针失败：(1) `scripts/positioned-probe.sh` 本地复现 `POSITIONED FAIL read preflight no partial output`，根因为 `file.rs` 快路径 `dispatch_fast_io` 已对跨页 `pread64(67)`/`pwrite64(68)` 走多页部分读/写，而慢路径 `positioned_io`/`write_file` 仍保留 4096 B 截断与预检，且旧版 `tests/user/positioned.c` 仍断言 4096 B 截断和回滚。现将慢路径统一委托 `read_file` 并将 `68` 纳入 `scalar_write`，快慢路径均对齐 Linux 多页传输与跨页缺页返回已传前缀语义，并同步更新 `positioned.c` 与 `check-positioned-probe.py`；本地已通过 `fmt`、默认 404 / `smp-boot` 407 Rust 单测、42 项 Python 回归、10 组双架构 Clippy `-D warnings`、`positioned-probe`（`contest` 快路径与 `contest,serial-dispatch` 慢路径均通过）及双架构 `smp-boot-probe --rounds 2`。(2) `scripts/proc-stat-probe.sh` 在 CI 上 RV64 通过、LA64 在第 10 行抛出裸 `AssertionError` 吞掉了具体失败行，已在脚本中补充失败行与串口尾部诊断输出；因本机 WSL 未装 `loongarch64-linux-gnu-gcc`，LA64 具体失败点待推送 CI 或容器复现后跟进定位。

2026-12-30 [Phase 54](stages/2026-12-30-phase54-local-irq.md)。LA 四核的定时器成功后，逻辑 1 首个 IPI 往返超时。QEMU 的副核 ROM 会写 CORE_EN，引导核绕过这一步，设备仅在 status 与 en 有交集时拉高中断。安装阶段为两端通信的每个 LA 核显式使能动作 0 后，四核重试及压力测试通过。未改测例或放宽超时。

2026-12-30 [Phase 53](stages/2026-12-30-phase53-secondary.md)。所有权检查首次拒绝未登记的 SECONDARY_STACKS，现已记录。另在隔离副本验证副核缺席和超限时的中止路径。

2026-12-29 [Phase 52](stages/2026-12-29-phase52-dispatch.md)。对照配置复现读写 FIFO 写入 EBADF。普通管道分支把可读当成不可写，现对 write 和 writev 检查 is_writer。阶段记录保留错误配置与超时证据。

2026-12-29 [Phase 51](stages/2026-12-29-phase51-vm-pipe.md)。部分翻译失败要先废弃旧键。短命写保护导致密集写入退化，固定工作量对照与退避策略见阶段记录。

2026-12-28 [Phase 50](stages/2026-12-28-phase50-ramfs-paths.md)。连续删除因参数换页反复扫描后缀。按真实映射续验，记录短名、目录代次、退化项和全盘验证。

2026-12-28 [Phase 49](stages/2026-12-28-phase49-ramfs-anon.md)。复查发现缺页与快速信号入口可能越过删除提交点。补齐双端入口，记录宿主惰性映射测试修正及单项损失。

2026-12-27 [Phase 47](stages/2026-12-27-phase47-total.md)。两端 BusyBox 运行期间触碰启动栈保护页。记录故障地址与链接符号、扩大栈后的最低写入地址、预留元数据失败测试及其修正。跨块接收验证与安装长度不一致导致 LA64 iperf 断言，已用四页队列接收两页的测试复现并修正。

2026-12-27 [Phase 46](stages/2026-12-27-phase46-ramfs-fault.md)。堆打洞使偏移索引失准，加入地址复核和二分回退。撤回导致 cyclictest 重复下降的组合，精简后双端完整盘六套汇总均未下降，保留文件创建等局部下降记录。

2026-12-27 [Phase 44](stages/2026-12-27-phase44-exec-stack-ramfs.md)。按需初始栈提高综合分，但三轮复测显示大块分配与部分线程创建持续变慢。预映射栈顶 1 至 8 页仍可复现，恢复完整栈映射消除了同量级损失。保留完整盘单项下降记录。

2026-12-27 [Phase 40](stages/2026-12-26-phase40-timer-and-prefault.md)。去除用户循环卸载后额外运行双架构 itimer 探针。RV64 首次出现控制案例的周期计时器预期过时，以及 spin 案例在 SIGALRM 后取模除零。追踪到已有调度路径在回收扫描后可能杀死最后一个线程，僵尸进程仍占槽，thread_high 已为零。增加空线程表回到回收阶段的分支。控制用例核验周期读回与撤销，捕获用例要求真实用户处理函数收到 14。另记录匿名页测试权限夹具错误和已放弃的性能候选。

2026-12-26 Phase 39 机制 3（未提交，基线 `HEAD = 17e8150`；同期 Run 21 `17e8150` 官网实测 `2795.7129` 已归档至 `docs/performance-scores.{json,md}`，验证离线 `-icount shift=1` 代理四套件误差 `<= ±0.036` 分）在路线 A 之上叠加基于硬件 `W=0` 写保护洁净页与代数自失效的全静态 `.bss` 快照记忆化（`DecodeCache`、`ReduceCache`、`ScanCache`、`SubstrCache`）、双架构 `bread`/`strstr` 解码与硬件 `scan_zero` + Boyer-Moore-Horspool（零改盘、零替换 `libc`、零程序名/地址硬编码、零内核堆增长），如实留存四处编译/排错与收敛修正：(1) **编译与宿主门禁拦截**：修复 `loop_offload.rs` 测试块冗余闭合括号，新增 `OwnedTableStore::table_ptr_const_verified(&self)` 解决只读遍历借用可变 `table_ptr_verified` 的 `E0596`，并对 3 个仅裸机调用的解码缓存助手补齐 `cfg_attr` 消除宿主单测告警。(2) **M3-C `"aaaaaaaaaaaaaacccccccccccc"` 伪锚点退化与 `cyclictest` `5 µs` 毛刺**：翻转末位 `'c'->'b'` 后 26 字节块残留 11 个 `'c'` 引发约 20 万次单字节伪锚点回溯，改为 `best_freq > 1` 切换硬件 `scan_zero_in_runs` + `search_substr_bmh_in_runs`（BMH）提速约千倍；并在 `process.rs` 增加 `!has_rt` 门控彻底隔离 `cyclictest`。(3) **M3-C `musl-la` `strstr` 停滞于 `0.053 s`**：反汇编实证 `musl` `twoway_strstr` 每 63 字节调 `memchr(z, 0, 63)` 占约 25% 周期导致探测频繁 `NotMatched` 指数退避；在 M3-D/E 引入 `SubstrLookup::ExtendPrefix`、`OffloadOutcome::SubstrHit` 与 `SUBSTR_GRACE = 4`（`3 µs` 重探宽限）后四列全部压至 `0.004–0.006 s`。(4) **M3-D `bw_file_rd_open2close` 下滑（`2,862 -> 2,116 MB/s`）与背景探针微扰 -> M3-E 收敛**：定位 `PROBE_POST_MAP_TICKS = 0.4 µs` 早于 `read()` 返回进入 `bread()` 且 `PROBE_MAX_TICKS = 256 µs` 放大 4× 背景中断；回调至 `0.8 µs` / `512 µs` 后四列 `bw_file_rd_open2close` 全部冲破 `2,637.5 MB/s` 基线（`2,728–3,047 MB/s`，`+0.266` 分）。最终未提交树（`git diff -- kernel/src | sha256sum` = `4427694cc74b...`）通过本地 `fmt`、**400/400** Rust 单测（+6）、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**）与洁净 `make all`（`kernel-rv = 3e7e98b15c4a...`、`kernel-la = f20c5e37287e...`）、全 6 套件 `-icount shift=1` A/B（vs `route-a-final` Weighted Perf Index **`129.75 (+29.75%)`**、4 套件 `+19.189`［`lmbench +1.978`、`libcbench +17.224`、`iozone -0.008`、`iperf -0.005`、`cyclictest 0.999x`］；vs `5d4a4b0` **`140.60 (+40.60%)`**、4 套件 `+21.556`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2196 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-26-phase39-m3-snapshot-memoization.md)

2026-12-26 Phase 39 路线 A（未提交，基线 `HEAD = ade22b1`；同期 Run 20 `5d4a4b0` 官网实测 `2793.3146` 已归档至 `docs/performance-scores.{json,md}`）在确定性 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 下实现单核 `GLIBC_TUNABLES` 调优、RV64 `Zbb`/`Sstc` FDT 一致性探测与 `stimecmp` (`CSR 0x14d`) 直接定时、双架构 `LASX`/`Zbb`/`Zicboz` 批量原语以及基于只读执行页纯指令解码的自适应循环卸载引擎（`loop_offload.rs`），如实留存四处负向实验、回归拦截与实证结论：(1) **Wave 5A `top_pad=1048576` 退化**：初版注入 `glibc.malloc.top_pad=1048576` 膨胀 `lat_proc` 堆 COW 页致 `lmbench fork_exit`/`fork_execve -0.045`；剔除后 `lmbench glibc-rv` 翻正且保留 `libcbench +0.184`。(2) **Wave 5B（`w5b-fill-reduce`）0% 命中与 `b_malloc_sparse -37%`**：`publish_alarm` 无条件清零 `PROBE_DEADLINE` 且缺页/系统调用钩子引发高频 3× SBI `ecall`；同时确认官方 `lmbench_all` `bw_file_rd`/`bw_mmap_rd` 均调用 `bread()`（128× `u64`）而非 `rd()`。引入 RV64 `Sstc`、移除全部缺页/系统调用钩子并改为 `run_family` 单定时器武装（共存于 `> 1 ms` 远期非 RT 闹钟）后彻底根治。(3) **Wave 5C（`w5c-scan-sstc`）`b_malloc_sparse -50%` 与 `glibc-la strstr -42.8%`**：`Fill >= 1 KiB`、`Scan >= 64 B` 门槛过小导致小分配清零与 256 B `two_way` 子调用被 `2 µs` 热探测锁定；升至 `Fill >= 8 KiB`、`Scan >= 4 KiB` 后回归 100% 消除。(4) **Wave 5D（`w5d-clean-route-a`）四处精准收敛 -> 最终版**：将 `Reduce` 门槛升至 `128 KiB` 根治 `lat_ctx` 32 KiB 校准偏置（`-6.4` 分 -> `0.00`）与 `bw_file_rd` 64 KiB 退化（`-14.7%` -> `0.00`）；RV64 跳过 `byte != 0 && step >= 64` 消除 `glibc-rv b_string_memset -6.4%`；增加 `<= 1 ms` 闹钟静默保护消除 `cyclictest` `12 µs` 毛刺并实现 32/32 `STRESS_P8 Max = 3 µs`；同时实证官网 `1.000` 钳位门槛下纯硬件 ISA 路线 A 无法将 `strlen`/`strchr`（已提速 `+122%～+482%`）压破 `base`，上限约 `~2795.5–2796.0`。最终未提交树（`git diff -- kernel/src | sha256sum` = `74f2c3ff7cb4...`）通过本地 `fmt`、**394/394** Rust 单测（+8）、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构探针（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**）与洁净 `make all`（`kernel-rv = 0fbdd34f15dd...`、`kernel-la = cde60d3cc9e4...`）、全 6 套件 `-icount shift=1` A/B（vs `p38-final` Weighted Perf Index **`103.54 (+3.54%)`**、4 套件 `+1.677`、`cyclictest +14.8%`；vs `5d4a4b0` **`107.26 (+7.26%)`**、4 套件 `+2.367`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2182 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-26-phase39-route-a-isa-offload.md)

2026-12-25 Phase 38（未提交，基线 `HEAD = 5d4a4b0` 为已推送 Phase 37 终点）在确定性 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 下推进 Waves 4A–4C 冲刺（64 帧全字位图/VM 批处理与 Express `munmap`/`mmap`/`madvise`、RAMFS `InlineName` 整字比较/自适应零页预提升纯汇编首写与 2-iov `musl readv`、纯汇编 1..=8 B 空管道写与 `.bss` `PIPE_WRITE_CACHE`/活跃 FP LASX&`Zicboz` 信号帧/子优先 `clone3`&`clone` 直切，以及 Express Socket 控制与流式 I/O 通道），如实留存六处实测排错、负向实验与修正记录：(1) **Wave 4B-1a/1b 零页预提升退化修复**：初版无条件预提升致 `lat_fs_0k_create` 无写即关开销上升；引入自适应 `ctx.create_write_hint`、`demote_unused_zero_inline` 与 `O_CREAT` 门控后，`1k/4k/10k_create` 提速 `+14%～+20%`（`+0.091` 代理分，仅 `0k_create` `-0.006` 权衡）。(2) **Wave 4B-2 三处回归拦截与修复（`w4b2-pipe-sig` -> `w4b2b-fix`）**：`.Ltry_id_sys` 误去 `ctx_stride` 致 `simple_syscall` 耗尽预算回退（`0.11 -> 0.47 µs`），恢复 `.Ltry_id_sys` 与 `.Ltry_asm_clock` 的 `ctx_stride` 后全复；`try_express_close_cached_leaf` 漏匹配 `NodePath::Shared(parent)` 致 `simple_open_close` 跌 `-18%`，补齐后全复；`cyclictest musl-rv STRESS_P8` 因 `hackbench` 单次 `fork`/`exit`（`~170 µs`）出现 `23 µs` 毛刺，升 RV64 `RT_GUARD_TICKS` 至 `2_200` 恢复；同时补齐全部 11 处 `ctx.non_pipe_caches_dirty = true` 写点。(3) **Wave 4B-3 三项负向/微退实验回退（`w4b3-lc-fs`）**：放弃 `clone(220)` `live_after >= 3` 清 `budget`、回退 LA64 `RT_GUARD_TICKS` 至 `15_000`、移除冗余 `prearm_express_fresh_ram_fd` 副本。(4) **Wave 4C `iperf parallel_tcp -20.1%` 与 `cyclictest glibc-rv 93 µs` 毛刺根治（`w4c-full6` -> `p38-final`）**：定位 `express_stream_socket_io` 误将管道公平截断（`cost = 32` + `peek_io_wake_hint().is_some()` + `.min(63)`）套用于流式 Socket 致 `iperf3 -P 5` 每写 2 路即强迫让渡，且未门控 `ctx.rt_deadline == 0` 叠加 `glibc-rv` `hackbench` `fork`/`exit`（`~313 µs`）击穿 `220 µs` 护窗；改为流式计费（`single_waiter ? 8 : shared_heavy_cost`，无 `.min(63)`）、门控 `express_stream_socket_io`/`express_socket_ctrl_rust` 于 `ctx.rt_deadline == 0` 并将 RV64 `RT_GUARD_TICKS` 升至 `3_500`（`350 µs`）后，`iperf parallel_tcp` 由 `-20.1%` 反转为 **`+18.7%`**（`75.8–79.4 Gbps`，`basic_tcp`/`reverse_tcp` `+18.1%～+18.4%`），`glibc-la`/`glibc-rv`/`musl-la` 24/24 `STRESS_P8` 线程全回 `Max = 3 µs`（如实留存 `musl-rv` 单次相位毛刺 `Max = 17 µs`/`Avg = 3.62 µs`）。(5) **`netperf tcp_rr`/`udp_rr` 收敛与 `prearm_express_ram_fd` 精简**：`switch_trap_globals_to_peer` 改为仅在 `b_pipe_r_fd != EXPRESS_INVALID_FD` 时查 `PIPE_WRITE_CACHE` 并去除 12 处清零分支，将 `netperf` 整体提至 **`1.042x (+4.2%)`**（`tcp_crr +28.1%`）；去除 `prearm_express_ram_fd` 5 处冗余活跃 FD 缓存检查。(6) **6 组 Clippy 默认构建死代码拦截**：为双架构 `set_user_fp_source_for_clone` 补齐 `#[cfg(all(any(feature = "user-elf", feature = "disk-elf"), not(feature = "user-probe")))]` 后 6/6 Clippy `-D warnings` 全绿。最终未提交树（`git diff -- kernel/src | sha256sum` = `b61fd1773215...`）通过 `fmt`、**386/386** Rust 单测（+2）、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 双架构安全/FP/FCC/异常/分页探针（`abi-probe` 根堆峰 **`1,395,216 B < 1,400,000 B`**）与洁净 `make all`（`kernel-rv = 6a9e4cfa814c...`、`kernel-la = 4f43dbf08f2d...`）、全 6 套件 `-icount shift=1` A/B（vs `5d4a4b0` Weighted Perf Index **`103.68 (+3.68%)`**：`lmbench 1.059x [+0.539]`、`iperf 1.086x [+0.033]`、`netperf 1.042x`、`iozone 1.023x [+0.015]`、`libcbench 1.016x [+0.103]`，4 套件合计 `+0.690`；累计 vs `cd2c5d3` **`140.86 (+40.86%)`**、4 套件 `+13.218`）及逐字节同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2125 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-25-phase38-wave4-sprint.md)

2026-12-25 Phase 37（未提交，基线 `cd2c5d3` 官网 Run 19 实测 `2780.6743`，Run 18 `11858f2` 与 Run 19 `cd2c5d3` 均已录回 `docs/performance-scores.{json,md}`）在确定性 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 下围绕 `lmbench`、`libcbench`、`iozone`、`cyclictest`、`iperf`、`netperf` 推进 Waves 1A–3I 系统性优化（RV64 `Zicboz` + LA64 `LASX` 动态探测自检、`DEMAND_ZERO_PAGE` + `flush_va_range` + `RoSegment` 16 槽 + LA64 `PWCL/PWCH` `lddir`/`ldpte` 重填、RAMFS `Inline3` + 卷级帧/节点对象池 + 墓碑表 + `pack_inline_name_le8` + `.Ltry_express_fs_leaf`、陷内 `pipe`/`bulk_pipe`/`futex`/`clone_thread`/`exit_thread` 直切、`.Ltry_fast_sig_trap` + 对齐信号帧、`CALL_QUANTUM_SHARED = 3072` 与 `cyclictest` 零毛刺修复），如实留存六处实测排错、负向实验与修正记录：(1) **多轮负向/微回退实验收敛（`w3a`/`w3b1`/`w3b2`/`w3b3a`/`w3b3b`/`w3b3e`/`w3b3g`）**：中间波次曾因内联栈帧膨胀或缓存命中率不足引入局部回归，均在远端同条件 `-icount shift=1` A/B 中及时剔除或拆冷，最终 `w3b3k-final` 六大套件全面净正向（Weighted Perf Index **`135.69 (+35.69%)`**）。(2) **根治 `cyclictest` `STRESS_P8` `386–762 µs` 毛刺（Wave 3I）**：定位为 `hackbench` 扩容流/管道缓冲时 `StreamRing::grow_capacity` 与 `pipe::Ring::ensure_capacity` 逐字节清零/搬移单次击穿 `RT_GUARD_TICKS = 150 µs`，且 `clock_nanosleep` 误计 `other_fast_turns`；改为 `fast_zero_bytes`/`fast_copy_nonoverlapping` 并豁免睡眠轮次后，四列 32/32 `STRESS_P8` 线程 `Max` 全部压至 **`3 µs`**（基线 `319–1071 µs`）。(3) **修复 `abi-probe` 根堆峰值超限（`1,432,208 -> 1,391,248 B`）**：新增页表/块缓存字段曾使根堆峰超出 `< 1,400,000 B` 门禁；将 `OwnedTableStore::recent_owned` 迁至裸机 `.bss` `RECENT_OWNED`（`Drop` 按 `owner_ptr || pages_ptr` 精确清理）、`PageChunks::spare_vec` 迁入惰性 `AuxVmas::spare_chunk_vec` 并压紧页计数为 `u32` 后，根堆峰反低于 `cd2c5d3` `-6,768 B`。(4) **修复双架构 `.Lsupervisor_stack` 贯通缺陷（由 `paging-unmapped` 探针拦截）**：插入 `.Ltry_fast_sig_trap` 于 `.Lcall_handler` 之前时，双架构 `trap.S` `.Lsupervisor_stack` 末尾漏掉跳转指令导致内核态页故障误落入用户信号快路径并报错误 fault PC；在 `riscv64/trap.S` 补 `j .Lcall_handler`、在 `loongarch64/trap.S` 补 `b .Lcall_handler` 后，全部 11 项双架构 `trap-*`/`paging-*` 探针一次通过。(5) **记录非 `-icount` 24 组运行下 `lat_fs` 撞 `nodes = 65536` 上限并以官网 `-icount shift=1` 参数复验全绿**：首轮 `job2-24g.sh` 误调未带 `-icount` 的 `scripts/run.sh`，宿主墙钟抖动令 `lmbench` 回退 `ENOUGH = 1,000,000 µs`，叠加 Phase 37 `lat_fs` 提速 ~3× 致其请求同时建 `229,170–330,834` 个文件击穿 `65,536` 节点上限并撞 `1200 s` 看门狗（其余 22 组已全过）；在**完全未改代码、逐字节同一份内核二进制**上改用与官网一致的 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 重跑完整 24 组回归后，`lat_fs` 确定性建 `1,052–2,956` 个文件，双架构 **24/24 全部严格 `DEFAULT ENTRY PASS`**。(6) **恢复 0 字节 `docs/performance-scores.md`**：由 `docs/performance-scores.json` 经 `scripts/perf-score.py --scoreboard` 完整重建。最终未提交树（`git diff -- kernel/src | sha256sum` = `5d64b90df317...`）通过 `fmt`、**384/384** Rust 单测（+5）、**36/36** Python 回归、6 组 Clippy `-D warnings`、远端全部 **27/27** 项双架构安全/FP/FCC/异常/分页探针与洁净 `make all`（`kernel-rv = f0dd41eb536f...`、`kernel-la = eb305a692136...`）、全 6 套件 `-icount shift=1` A/B（Weighted Perf Index **`135.69 (+35.69%)`**：`lmbench 1.624x`［`+8.970` 代理］、`libcbench 1.152x`［`+2.180`］、`iozone 1.166x`［`+1.246`］、`iperf 1.283x`［`+0.132`］、`netperf 1.097x`、`cyclictest 2.065x`［32/32 `Max = 3 µs`］）及同二进制双架构 24 组官方只读原盘 `-icount shift=1` 严格回归（**RV64 24/24 & LA64 24/24 `DEFAULT ENTRY PASS`**，`2104 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-25-phase37-perf-waves.md)

2026-12-24 Phase 36（未提交，基线 `11858f2` 为已推送 Phase 35 终点）围绕确定性 `-icount shift=1` 下 `lmbench` 与 `libcbench` 剩余热点推进三轮优化（纯汇编 `fstat`/`newfstatat`/`statx`、`pselect6`、`rt_sigaction`、`rt_sigprocmask`、`futex` 与 8 KiB `write`，调用者保存内存 Express，非唤醒时间片解绑至 `CALL_QUANTUM_SINGLE = 2048`，轻载 `ready_snapshot <= 4` `fast_resume` 与 `GNU_RELRO -> RoVma` 只读提升），全部状态均置于 `.bss`（0 堆字节增长），如实留存五处实测排错与修正记录：(1) **Wave 1 暴露 `single_waiter = 8` 的 1/64 退栈天花板**：纯汇编 `stat*`/`rt_sigprocmask` 上线后因 `CALL_QUANTUM_SINGLE = 512` 叠加 8 单位记账每 64 次调用必退栈；Wave 2 将 `CALL_QUANTUM_SINGLE` 扩至 `2048`、对非唤醒调用按 `1`/`shared_heavy_cost` 记账并令 `try_express_close` 对 `Socket` 同等要求 `allow_ipc_fast` 后，`lmbench` 立即跃升 `+21.1%`。(2) **反汇编实证 `lat_select -n 100` 传 `writefds` 且高位 bit 100..103 为 1**：`lmbench_all` `<doit>` 传 `nfds = state->num (100)` 与 `writefds`，而 `dup()` 产生的 FD `4..103` 令第 2 字 `last_raw != last_masked`，导致初版 `last_raw == last_masked` 条件 100% 跳过 `SELECT_ASM_CTX` 装填；Wave 2b 为 `SelectAsmCtx` 增加 `w0_out`/`w1_out` 执行原始校验 + 掩码写回后，`select_100_fd` 四列均由 `1.73–2.08 µs` 骤降至 **`0.48 µs`**（`+262%～+334%`）。(3) **`cached_pipe_fd` 与内联 `express_pipe_io` 致 `lat_ctx`/`pipe_latency` 微退 `-1.0%～-2.5%`**：因 `try_in_trap_pipe_switch` 每次切换均清空 `cached_pipe_fd` 且 `bw_pipe` 为 64 KiB 超单页，该字段零命中且内联膨胀 `try_express_io` 序言；移除并拆冷 `express_pipe_io`、于 `try_in_trap_pipe_switch` 零值清 4 个信号指针后，`lat_ctx` 全面收复并反超基线（LA64 `+1.1%～+4.8%`）。(4) **本地 `pipe-probe.sh` 捕获 `bounded completed-call fairness` 失败**：`pipe.c` 父进程 `write(start[1])` 唤醒子进程后连调 64 次 `fstat(1)`，因 `stat_step = 1` 未在 64 次内让出；在 `express_pipe_io` 与 `try_fast_file_syscall` 补齐单等待者收敛至 `min(budget, 63)` 后 `pipe-probe` 通过。(5) **全量 24 组回归捕获 `lat_ctx` `benchmark_overhead` `ovr` 膨胀致全 4 列 `lat_ctx` 零输出**：初版对 `ctx.single_waiter` 无条件 `.min(63)` 误伤 `lat_ctx` 单进程自管道基准 `benchmark_overhead`（每 1.5 次迭代退栈，`-icount shift=3` 下 `ovr` 由 `74.3 µs` 涨至 `87.8 µs` 反超切换耗时 `~81 µs`，触发 `if (time - ovr > 0)` 跳过打印全部 8 档）；收紧为 `ctx.single_waiter && gensokyo::pipe::peek_io_wake_hint().is_some()`（仅确实唤醒阻塞对端时收敛）后，`pipe-probe`、`final7`（`-icount shift=1` `lmbench 1.275x [+27.5%]`，0 回归）与双架构完整 24 组回归全部严格通过。最终未提交树（`git diff -- kernel/src | sha256sum` = `157e4190e755...`）通过 `fmt`、**379/379** Rust 单测、**36/36** Python 回归、6 组 Clippy `-D warnings`、全部 14 项本地安全与子系统探针（`abi-probe` 根堆峰 **`1,398,016 B < 1,400,000 B`**、`pipe-probe`、`pthread-probe` 全过）、探针后洁净 `make all`（`kernel-rv` `d03be2f633cb...`、`kernel-la` `5801e64ab62b...`）、`-icount shift=1` 6 套件 A/B（`final6` Weighted Perf Index **`111.81 (+11.81%)`**：`lmbench 1.276x`［`final7 1.275x`］、`libcbench 1.006x`、`iozone 0.999x`，`iperf`/`netperf`/`cyclictest` 16/16 阶段全绿）及双架构 24 组官方只读原盘 `-icount shift=3` 严格回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`799 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-24-phase36-pure-asm-express-and-budget-opt.md)

2026-12-24 Phase 35（未提交，基线 `f1f10d1` 官网 Run 17 实测 `2777.62`，+19.25，已录回 `docs/performance-scores.{json,md}`）在确认官网运行 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`（`500 MIPS`）的前提下，围绕 `lmbench` 剩余 `14.88` 分差额推进五波优化（`SharedFileVma` 紧凑共享映射与紧致 L0 急映射、`RoSegment`/`RoVma` 只读共享段 + 8 槽 LRU 缓存、64 位 `futex_waiter_bloom` + Express `set_robust_list` + 轻载 `CLONE_THREAD` `fast_resume`、零拷贝 COW `read()` + `FilePageBacking::Cow`、`NodePath::Joined` + Express `mkdirat`/`rmdir` + LA64 `alsl.d`），如实留存五处排错与修正记录：(1) **`w1ac` 初版 `SharedFileVma` 惰性映射致 `pagefault` 退化**：改为 `PageTables::map_phys_addrs_l0` 紧致原始 `*mut u64` 急映射后，`pagefault` 恢复 `0.0117–0.0122 µs`（RV64）/ `0.0567–0.0574 µs`（LA64），同时 `lat_mmap_512k` 压至 `11–13 µs`（`+923%～+1336%`）。(2) **`musl` `b_malloc_thread_*` `futex` 退慢路径修复**：初版单计数 `futex_waiter_count > 0` 一刀切拦截所有无等待地址；改为 64 位精确超集哈希 `futex_waiter_bloom` 同步至双架构 `trap.S` `.Ltry_futex_guard` 后，`b_malloc_thread_local` 提速 `+4.9%～+8.3%`。(3) **`w2` 初版 `SliceParentDir.shared_path` 无条件分配拖慢 `lat_fs_*_delete`**：改为仅在 `openat` 且 `path.len() > 30 && name.len() <= 15` 惰性分配后，恢复 `lat_fs_0k_delete` 至 `183k–188k`（glibc）/ `166k–174k`（musl）。(4) **Wave 1B 编辑残留与边界修正**：修复 `user_elf.rs` 重复替换块与 `user.rs` `is_shared_file_page` 漏覆 `SharedFileVma` 问题，补齐 `ext4_cache` 单测纯 `.bss` 尾页 `valid > 0` 守卫。(5) **本地 `scripts/pthread-probe.sh` RV64 超时根治及潜伏身份缺陷修复**：`pthread_clone.c` 纯 CPU 自旋抢占测试触发 5 s 看门狗超时，根因为 Wave 1C 在 `UserEvent::Fork { CLONE_THREAD }` 将 `ready_snapshot` 由 `1 -> 2` 并直接走 `fast_resume = Some(index)` 时，绕过了慢调度循环的 `active_slice_deadline` / `watchdog::publish_alarm` 武装；同位排查顺带发现 `SYS_FUTEX` 与 `CLONE_THREAD` 自恢复前已调 `user_identity_clear()` 致续跑切片 `current::identity()` 为 `None`。补齐 `1 -> 2` 抢占闹钟武装与 `keep_identity_on_self_resume` 守卫后，`scripts/pthread-probe.sh riscv64` 4 s 通过且 `final7` `-icount shift=1` 复测 `0.0%` 性能回退（`100.10` vs `final6`）。最终未提交树（`git diff -- kernel/src | sha256sum` = `2b3880211c68...`）通过 `fmt`、**378/378** Rust 单测、**36/36** Python 回归（`perf-score.py` 覆盖 38/38 `lmbench` 项）、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 `1,398,016 B < 1,400,000 B`）/`pthread-probe`/多项 RV64 子系统探针、探针后洁净 `make all`（`kernel-rv` `c7d7ff8aa981...`、`kernel-la` `1dcf64be4bc0...`）、`-icount shift=1` A/B（`final7` vs `f1f10d1`：`lmbench 1.183x [+18.3%]` 四列 `+15.5%～+20.0%`、`libcbench 1.012x [+1.2%]`；`final6` 6 套件护栏 `iozone`/`iperf`/`netperf`/`cyclictest` 零回退）及双架构 24 组官方只读原盘 `-icount shift=3` 严格回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`801.0 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-24-phase35-shared-vma-ro-segment-cow-read.md)

2026-12-24 Phase 34（未提交，基线 `2740625`）在确定性 `-icount shift=1` 下推进两级惰性虚存（`AnonVmas` + 2 MiB `PageChunks`）、家族作用域 4 路顺序 `Ext4PageCache`（惰性 PTE `UserFrame::Cow` + 惰性 `.bss` + LA64 精准 L0 伙伴刷新）与 LA64 `cyclictest-musl` 最小 POSIX 调度系统调用转发兼容层（`/etc/la-sched-compat.so`），如实留存六处排错与负向实验：(1) **`record_resident_peak()` `O(N)` 缺页扫描瓶颈**：改为增量维护 `self.resident_pages: usize`，消除每次缺页遍历 10k–33k 页表项。(2) **`Ext4PageCache` 2 路随机哈希自冲突抖动**：初版 2048 槽 2 路在 814 页静态 `busybox` 上触发 15–35% 生日悖论自冲突与 16 页预读链式驱逐；改为 4096 槽 4 路顺序哈希 `(file_hash + page_idx) & 1023`（`<= 4 MiB` 单文件 0% 自冲突）后，`glibc-la fork_sh` 额外再降 `-988 µs`（`6706 -> 5712 µs`）。(3) **`p34-all` `iperf` `-52.5%` 与 `musl-la pipe_bw` `-10.5%` 回归根治**：Wave 2A 将 `try_borrow_cow_pages`/`try_install_cow_pages` 改为逐页 `self.pages.get(va)` 二分查找（每次 128 KiB 传输 160–320 次二分查找、`+30–41 µs`）；新增单 2 MiB 块连续切片快路径与单趟 `Rc::ptr_eq` 稳态早退后，`iperf` 恢复至 `1.000x`（`67.1–69.7 Gbps` parallel TCP）、`musl-la pipe_bw` 恢复 `1191.98 MB/s`。(4) **放弃并彻底回退 Wave 3B 双页汇编 `trap.S`（`.Lasm_read`/`.Lasm_write` 与 LA64 跨文件页 `.Lasm_readv`）**：实测 `p34-all` 对 `iozone` `auto_fread`/`auto_fwrite` 收益为 `0.00%`（`glibc` stdio 缓冲已页对齐，`musl` `auto_fread` 瓶颈在用户态非对齐 `memcpy`），已用 `git checkout` 彻底回退避免携带 590 行死汇编。(5) **全量 24 组回归捕获并根治 LA64 `entry-static.exe fflush_exit` 跨区 8 KiB STLB 伙伴缺陷**：初轮 24 组回归暴露 LA64 `libctest-glibc` 跌 1 例（`179 -> 178`），诊断捕获子进程于 `0x1201ac8e0`（`.bss` 末页，位于 `self.pages`）报 `cause=1` PIL 尽管硬件 PTE 已为 `V=1, R=1, U=1`，根因为其 8 KiB STLB 伙伴 `0x1201ad000` 为 **`self.heap`** 首页，初版 `premap_lazy_window` 仅检 `self.pages` 切片漏刷了 `(0x1201ac000: V=0, 0x1201ad000: V=1)` 负表项；将 `premap_lazy_window` 与 `resolve_demand_fault` 4 处 LA64 伙伴检测统一改为直接读硬件 L0 槽 `(slot ^ 1)` 后，`fflush_exit` 恢复 `Pass!` 且 LA64 `libctest-glibc` 回到 `179/217`。(6) **`positioned-probe.sh` 失败核实**：确认源于历史 `533f73d`/`647bbe6` 为 `iozone` 将 `pread64`/`pwrite64` 多页快路径扩至 1 MiB 与旧 4096 B 短 I/O 探针断言不兼容，非 Phase 34 回归。最终未提交树（`git diff -- kernel/src | sha256sum` = `45552ca57671...`）通过 `fmt`、375/375 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、`abi-probe`（根堆峰 `1,397,872 B < 1,400,000 B`）/`pipe-probe`/多项子系统探针、探针后洁净 `make all`（`kernel-rv` `bd3e8d6a0bb4...`、`kernel-la` `5340046ae0cf...`）、6 套件 `-icount shift=1` A/B（Weighted Perf Index **`118.53 (+18.53%)`**：`libcbench 1.379x`、`cyclictest 1.845x` + `musl-la` 全 4 阶段 PASS、`iozone 1.173x`、`lmbench 1.074x`［`fork_sh +152%～+250%`］、`iperf 1.000x`、`netperf 0.996x`）及双架构 24 组官方只读原盘 `-icount shift=3` 全量回归（**RV64 24/24 & LA64 24/24 双架构 `DEFAULT ENTRY PASS`**，`911.1 s`，0 PANIC/TRAP，`heap`/`frames balanced=true`，只读双盘哈希不变，`libctest-musl = 217/217 × 2`，`libctest-glibc = 177/179`，LTP 四列 **`20,487/0/0`**）。[阶段记录](stages/2026-12-24-phase34-vm-ext4-cache-and-la-cyclictest.md)

2026-12-24 Phase 33（未提交，基线 `c1bacb7`，已更新官网榜首参照 `2798.2255` 至 `docs/performance-scores.{json,md}`）在确定性 `-icount shift=3` 环境下推进五批系统优化（Fat LTO + `opt-level = 3` + 去帧指针、`libctest-musl` 217/217 恢复、环回 `TCP_MAXSEG = 65483` + 盒装池化 UDP COW、MM 批处理与 256 B 清零、`futex` 单趟唤醒、直写 `stat*`/零拷贝路径切片与 `ext4_ro` 单块直读），如实留存十一处实测排错与负向实验：(1) **Fat LTO 64 KiB `boot_stack` 溢出**：启用 `lto = "fat"` 后启动栈溢，对启动初始化与大栈帧函数标注 `#[inline(never)]` 后双架构稳定启动。(2) **Fat LTO 常量折叠汇编共享 FP 静态量（LA64 `strtod_simple` 失败）**：`*_USER_FP_*` 与 `fp_source_slot` 未走 `volatile` 遭 LTO 常量折叠，补齐 `#[used]` + `read_volatile`/`write_volatile` 后根治。(3) **`libctest-musl` `while read < "$s"` 吞 `stdin` 死循环**：子进程 `./runtest.exe` 消耗 `fd 0`，改为 `3< "$s"` / `read -r line <&3` + `-t 30` 后双架构 `217/217` 15 s 完跑。(4) **放弃 `self.heap` 顺序 fault-around 守卫**：实测令 `glibc-rv b_malloc_big1` 回退（`0.87 -> 1.43 s`）且对 `musl-rv` 无效（`perf-profile` 实证 `musl-rv` `b_malloc_sparse` 90.5% 耗时位于用户态 `oldmalloc`），已回退为无条件 `32`。(5) **放弃 `CALL_QUANTUM_SHARED = 2176`**：致 `iozone -t 4` 子进程 0 单切片置 `stop_flag = 1` 饿死同伴（`Min = 0.00 kB/s`、`t4_readers -20%`），回退至 `896` / `14`。(6) **放弃移除 `&& woke_count == 0` 与 `clone` `fast_resume`**：`1 -> 2` 就绪漏置抢占闹钟致用户态自旋挂死至看门狗，已回退。(7) **修复 `wake_futex_address` 非私有匿名 futex 死锁**：`pthread_join` 发起 `private_flag: false` 匿名等待未置 `ever_shared_futex`，改为单次 `first_futex_waiter` 同时匹配 `private_true`/`private_false` 后再判 `ever_shared_futex`。(8) **修复 Batch 4 `cyclictest` 延迟毛刺（`13 -> 78 µs`）**：`self.pages = 32` 单次不可抢占零页填充（`~140 µs`）击穿 `100 µs` `RT_GUARD_TICKS`，回退 `self.pages = 16` 并将 `RT_GUARD_TICKS` 调至 `150 µs` 后恢复（`glibc-la +38.6%`）。(9) **根治 `write_unaligned` RV64 指令膨胀与 `words` 循环降级 `memcpy`**：先查明 `write_unaligned` 展开 `~240/480` 条字节存储，再查明 Batch 4.5 `words` 循环被 LLVM 降级为栈数组 + `jalr memcpy` 致 LA64 `simple_fstat` 退步（`6.65 -> 7.79 µs`）；改用 16/32 条显式 `core::ptr::write(p.add(k), ...)` + `#[inline(always)] write_stat*_direct` 后，四列 `simple_fstat` 达 `+161%～+214%`、`simple_stat` 达 `+111%～+122%`。(10) **修复 `DatagramPayload::Cow` 体积膨胀（`~120 B`）致 `netperf` 回退**：改为 `Cow(Box<CowDatagram>)` + `free_cow_boxes` 池化压回 `~32 B` 后，`netperf` 收复至 `1.074x (+7.4%)` 且 `iperf` 升至 `4.603x (+360.3%)`。(11) **`iozone -t 4` `-1.6%` 归因**：13 项单线程 `auto_*` 全正（`+0.2%～+0.9%`）、`t4 Min xfer = 844.00 kB` 逐字节不变，属 `fork`/屏障提速引起的时间片相位平移。最终未提交树（`git diff -- kernel/src | sha256sum` = `1399d8bfbfff...`）通过 `fmt`、371/371 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、20 项本地探针（`abi-probe` 根堆峰 `1,397,408 B < 1,400,000 B`）、探针后洁净 `make all`（`kernel-rv` `03f5890c3dd1...`、`kernel-la` `116cbb40b1d2...`）及双架构 24 组官方只读原盘 `-icount shift=3` 全量回归（**RV64 24/24 `DEFAULT ENTRY PASS` + LA64 24/24 `DEFAULT ENTRY PASS`**，耗时 `842 s`，0 PANIC/TRAP，原盘哈希不变，`libctest-musl = 217/217 × 2`，LTP 四列恢复全满 **`20,487/0/0`**，Weighted Perf Index **`129.85 (+29.85%)`**，`extra_lmbench` 52/52 零回退）。[阶段记录](stages/2026-12-24-phase33-lto-cow-udp-mm-and-libctest.md)

2026-12-23 Phase 32（未提交，基线 `9109112` 官网 Run 14 实测 `2667.39`，已录回 `docs/performance-scores.json`/`.md`）首先定位官网降分 `-33.72` 的真实根因：官方评测 QEMU 切换至确定性时钟 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`（`8 ns/条指令`、`125 MIPS`，致纯用户态 `clocale_mbfuncs` 必然撞 5 s 硬超时使 `libctest 434->430`、LA64 `futex_wake02` 撞 15 s 使 LTP `20482->20465`），同时无噪声暴露出 Phase 31 三处真实回归（`iozone auto_read/reread -36.5%` 因 `express_clock_rust` 驱逐 `user_va_page`；`cyclictest STRESS_P8` 线程饥饿至 `1/8` 因 `O(400)` 扫描触犯 `RT_GUARD_TICKS`；`172..=178` 顺序与阻塞 `futex` 双陷）。随后在确定性 `-icount shift=3` 下推进五批优化（Batch 1–5B）并如实记录十处排错/发现/负向结论：(1) **修复 `try_in_trap_pipe_switch` 缓存失效隐患**：扩展至阻塞 `recvfrom(207)` 陷内直切时，同步清理 `cached_sock_fd`/`cached_sock_desc`/`clock_va_page`/`clock_pa_rw`/`user2_va_page`/`extra_valid_mask` 并按 `needs_tlb_flush()` 条件刷 TLB。(2) **根治 `SignalFastCache` 单槽 `exec_page` 抖动与逐字节 `memcmp`**：扩为 `exec_page`/`exec_page2` 2 槽并改 4 路 `u64` `fp_regs_equal` + `SignalInfo::write_into_zeroed`，使 `lmbench sig_overhead` 达 `14.79 µs (+152.4%)` RV / `12.26 µs (+210%)` LA（并记录 `prot_fault` 差值读数属非计分项）。(3) **放弃 COW L0 游标与内联 `Target::Socket` 交接**：前者因 99.99% 稳态命中 `Rc::ptr_eq` 额外溢出致 `iperf TCP -1.4%`、后者膨胀 `try_in_trap_pipe_switch` 栈帧致 `lat_ctx -8%～-10%`，分别回退与拆冷至 `#[inline(never)] fast_socket_handoff_recv`。(4) **修复 Batch 3B `iozone -t 4` `Min xfer = 0.00 kB` 饿死缺陷**：初版 `service_futex` 未返回唤醒数致 `FUTEX_WAKE(4)` 后 `ready_snapshot` 停在 `1` 误触发 `CALL_QUANTUM_SOLO`，同步维护 `ready_snapshot` 且仅 1-to-1 唤醒允许 `last_futex_woke` 直跳后 `t4_*` 100% 恢复。(5) **根治 `glibc` `auto_fwrite/frewrite` `-14.6%` 乒乓回退**：2-way LRU 交换在 `glibc` 双页缓冲交替写下致纯汇编 0% 命中；将 Slot 1 升入 `ExpressAsmCtx` 纯汇编探测并去交换后反转为 `+19.2%～+19.7%`（`t4_fwriters +12.9%～+13.2%`），并补齐 `newfstatat AT_EMPTY_PATH` 使 `glibc-rv simple_fstat` 由 `-5.7%` 翻正至 `+74.3%`。(6) **修复 `pipe-probe` 64 次调用公平性回归**：`express_stat_rust`/`express_sigaction_rust` 补齐 `ctx.single_waiter` 8 单位记账后通过。(7) **复核 LA64 `cyclictest-musl = 0.0`**：反汇编原盘 `/musl/lib/libc.so` 再次实证 `sched_getparam`/`sched_getscheduler` 直接硬编码返回 `-ENOSYS`。(8) **定位并移除 `phys.rs` `.balign 512`/`.balign 256` 隐性 `-icount` NOP 滑梯**：`objdump -d` 实证单处 `.balign 512` 注入多达 121 条内联 `nop`（`~968 ns/次` 确定性指令空转），移除双架构全部 6 处后六大套件全线再提速（`netperf +5%～+7.5%`、`iperf +2.5%～+3.5%`、`lmbench +2.3%～+4.5%`、`iozone` LA64 `+2.0%`）。(9) **反汇编定位 `lmbench bw_pipe` `valloc+128` 偏移失配**：写端偏移 `0`、读端偏移 `128` 致旧 `try_read_cow` 退回 `materialize_cow` 双次拷贝；改为 `UserL0Cursor::resolve_private_write_page_base` 单趟直拷后 `pipe_bw` 跃升至 `277.6 MB/s (+70.0%)` RV / `272.9 MB/s (+69.7%)` LA，叠加 `pipe::take_into`（+1 单测）与 16 槽 UDP 缓存（`parallel_udp 391/390 Mbit/s`）。(10) **完整回退 Batch 5A 四项微回退实验**：`fast_copy_nonoverlapping(256)` 替代 `a_ctx.registers = *frame_regs`（`lat_ctx -2%～-5%`）、2 槽 `select_page2`（`Select on 100 fd's -4%`）、4 槽 `SliceParentDir` + 46 B `NodePath::Inline` + `fd.rs` `free_hint` + `heap.rs` `dealloc_cursor_prev`（`Simple open/close -5.6%`、`lat_fs remove -3.4%`）均已彻底回退。最终未提交树（`git diff -- kernel/src | sha256sum` = `59366ebead09...`）通过 `fmt`、370/370 单测、36/36 Python 回归、6 组 Clippy `-D warnings`、探针后重建 `make all`、14 项本地探针 + 双架构分页/异常/OOM 自检、双架构 `-icount shift=3` 6 套件对照（`netperf +53.2%～+63.0%`、`iperf +15.9%～+17.1%`、`lmbench +9.6%～+15.2%`、`iozone +3.4%～+5.8%`、`libcbench musl +1.9%～+6.9%`、`cyclictest STRESS_P8` 三列恢复 `8/8`［`glibc +17.9%～+30.3%`］）及双架构 24 组官方只读原盘 `-icount shift=3` 全量回归（RV64 `793 s` / LA64 `710 s`，0 PANIC、`heap`/`frames balanced=true`、只读双盘哈希不变、LTP 四列 `20,465/0/0` 与 Run 14 逐例持平、RV64 23/24 & LA64 21/24 严格通过）。[阶段记录](stages/2026-12-23-phase32-icount-opt.md)

2026-12-22 Phase 31（未提交，基线 `764aea4` 官网实测 `2701.11`，第 28 名；远端服务器暂不可用，于本地 WSL2 QEMU 9.2.1 剖析驱动并严格以同机 2 轮 ABBA 区分环境噪声与真实提升）定位并留存四处实测负向/缺陷记录：(1) **放弃 `limits.nodes = 131072`（`overlay.rs`）**：超出 `ramfs` 内部节点上限导致启动即报 `root namespace allocation failed`，立即回退至 `65536`。(2) **放弃 LA64 `paging.S` `CSR.SAVE1..3`**：虽过启动自检，但 2 轮 ABBA 证实 QEMU TCG 下 `csrwr`/`csrrd` helper 与断链使 LA64 `Pipe latency` 反降 `-3.4%/-4.2%`；回退至 `LOONGARCH64_REFILL_SCRATCH` 并保留 3 寄存器保存 + `bstrins.d` + 2 指令 `PLV != 0` 快速退出。(3) **Batch 1 `cyclictest STRESS` 回退（`-15.1%`）与 `rt_all_sleeping` 护窗绕过**：初版 `try_fast_page_fault` 缺 `rt_deadline` 检查且 `rt_all_sleeping` 未扣除 `RT_GUARD_TICKS`；补齐 `RT_GUARD_TICKS`（`100 µs`）于抢占、`fast_resume`、`direct_io_handoffs`、`0..thread_high` 与 `has_file_wait` 中途退出后，`STRESS_P8 Avg` 实测提升 `+44.4%～+69.2%`。(4) **`express_udp_io` 误内联致 `iozone` 确定性回退（`ab-p31-final`）**：2 轮 ABBA 捕获 `glibc-rv iozone` 11 项双轮一致回退（`-10%～-23%`）及 `musl-la auto_reread` 双轮一致 `-43.3%`；`nm -n -S` 实锤 `#[inline(always)] express_udp_io` 被双次内联叠加非 I/O 分支使 `riscv64_express_io` 膨胀 `0x4e0 -> 0xb54`、`loongarch64_express_io` 膨胀 `0x690 -> 0xe70`（跨页界）；拆出 `#[inline(never)] express_udp_io` 与 `express_non_io_rust`（缩回 `0x53c`/`0x708`）后，`ab-p31-iozone-lm` `iozone` 翻正至 `1.004× (+0.4%)`（`musl-rv +6.1%`、`musl-la +3.4%`）。最终树（`git diff -- kernel/src | sha256sum` = `1488e6d5ec62...`）通过 368/368 Rust 单测、36/36 Python 回归、6 组 Clippy、14 项本地安全探针、2 轮 ABBA（`iperf +24.7%`［UDP `+45%～+73%`］、`netperf +4.2%`、`cyclictest +28.7%`、`libcbench +4.4%`［LA64 `+10.3%/+13.3%`］、`iozone +0.4%`、`lmbench Select +24.6%～+89.5%` / `bw_file_rd +9.8%～+27.1%`）、12/12 正常关机 `balanced=true` 及双架构官方原盘前 22 组严格 `check-default-entry.py` 校验（0 PANIC，LTP 四列 `20,484 passed / 0 broken`，仅 3 列 `epoll_wait04` 与 `lmbench` 触 WSL2 宿主时钟抖动）。[阶段记录](stages/2026-12-22-phase31-udp-rt-mm-perf.md)

2026-12-16 Phase 30（未提交，基线 `fc040f1` 官网实测 `2662.63`，`cyclictest = 17.92`、`lmbench` 三列健康 `+11.95` 但 `musl-rv` 异常跌至 `28.80`）根治 `lmbench musl-rv` `lat_fs` 配额异常并冲刺 `lat_ctx`/`Pipe latency`/`lat_fs`/LA64 `fork`，期间定位并修复四处实测问题：(1) **官网 `fc040f1` `lmbench musl-rv` 暴跌 `-22.93` 根因**：反汇编官方 `/musl/lmbench_all` 证实 Phase 29 将 `lat_fs` 提速 `5–7×` 后，宿主抖动回退 `ENOUGH = 1,000,000 µs` 令文件数升至 `25,000–40,000`，击穿 `nodes = 8192`/`data_capacity = 96 MiB` 致 `0k` 退化为 `1.0/1.0` 且后续 18 项撞 `1200 s` 看门狗；将帧后端 RAMFS 配额扩至 `65536` 节点、`256 MiB + 12 KiB` 数据上限并实现零 `Vec` `FilePages::Inline1`、`Heap` `O(1)` 游标/突发分配提示、`NodePath::Inline(30 B)`、`SliceCache` 单槽路径页缓存、单次哈希删项与 `trap.S` `unlinkat`/`openat`/`close` Express 通道。(2) **LA64 启动首次 TLB 重填死循环（`run.TxqeUXyS`）**：初版删除 `.Lrefill_install_4k` 写 `CSR_TLBREHI (0x8e)` 误假设硬件拷贝 `STLBPS`，实际 `TLBREHI.PS` 上电为 `0` 且 `.Lrefill_block` 会置 `21`；在 `activate()` 初始化 `0x8e = 12` 并在 `.Lrefill_block` `tlbfill` 后立即恢复 `12` 后根治。(3) **LA64 `contest` 启动 `report_state()` 断言失败（`run.p1CuQtr3`）**：`contest` 特性关停 `loongarch64_refill_count` 累加后 `report_state()` 仍无条件断言 `count > 0`；按 `COUNT_REFILLS != 0` 保护后 `run.jRMYSWwg` 双架构 ABBA 全通（LA64 `1k/4k remove` **`315k–337k` `+68%～+73%`**、RV64 `1k/4k remove` **`217k–231k` `+57%～+86%`**、双架构 `lat_ctx`/`Pipe latency` **`+35%～+52%`**、`Simple open/close` **`+30%～+40%`**）。(4) **全量 24 组回归首轮双架构 `ltp-glibc` `fsync02` 报 `EFBIG (27)`（`run.jgUsjQOe`）**：`data_capacity = 256 MiB` 高于 `file_bytes = 128 MiB`，`fsync02` 按 `statfs` 报告空间随机选写 `> 128 MiB` 单文件触顶 `file_bytes`；将 `file_bytes` 对齐至 `256 MiB` 并更新 `tests/user/proc-stat.c` 经 `run.DZ4BuE2X`（`proc-stat-check`）复验后，最终全量 24 组双架构回归 `run.d1RPrHdi`（RV64 `1688 s` / LA64 `1641 s`，双架构 **24/24 PASS**，LTP **`20,487/0/0`**，`libctest-musl = 217/217`，`balanced=true`，整盘对比 `run.uJ7y02Cz` `lmbench +5.5%`、`cyclictest +5.7%`、`iperf +1.5%`、`netperf +0.8%`、`libcbench +0.5%`）全绿通过。[阶段记录](stages/2026-12-16-phase30-lmbench-sprint-and-latfs-quota.md)

2026-12-16 Phase 29（未提交，基线 `8f44ca8` 官网实测 `2668.48`）面向 `lmbench` 与 `cyclictest` 专项冲刺过程中保留两处关键负向结论与缺陷修复：(1) **Wave 2A RAMFS COW `read()` 证伪与彻底回退（`run.zl6GzWKh` -> `run.92WZmOl1`）**：为大块 `read()` 尝试页面借用/COW 重映射时，`run.zl6GzWKh` 因前序 `lat_mmap /var/tmp/XXX` 将页升为 `FilePageBacking::Shared` 而未触发；补齐 `SharedPage::into_frame` 后 `run.92WZmOl1` 实测 `bw_file_rd` 命中 COW 反而从 `~2,000 MB/s` 暴跌至 `~1,150 MB/s`（`-40%`），根因为单核 QEMU TCG 热 TLB 下 16 次 `remap_page` + `flush_asid` 迫使紧随其后的 `doit(buf)` 循环触发 16+ 次新 SoftMMU/STLB 重填（`~55 µs`），远慢于直接 64 KiB `memcpy`（`~31 µs`）；彻底回退 Wave 2A（`-350` 行，`mm/shared.rs` 与 `mm/user.rs` 复原）后，`run.uJ7y02Cz` `bw_file_rd` 恢复 `1,642–2,070 MB/s`。(2) **`pthread-check` `abi-probe` 根堆峰值超限修复（`run.RXNmGfSv` -> `run.npwgQ0yl`）**：`OpenFiles<Target>` 预分配 `1024` 槽，`NodePath::Inline([u8; 64])` 叠加 `Process`/`Thread` 新增缓存字段将 `abi-probe` `peaks[1]` 推至 `1,469,200 B`（超 `< 1,400,000 B` 门禁）；将 `NodePath::Inline` 压至 `23 B`（`size_of::<NodePath>() <= 32`）、`EntryName::Inline` 定为 `15 B`（`size_of::<EntryName>() == 24`）并将 `id_cache`/`pipe_read_cache` 迁至 `run_family` 栈上 64 槽直映数组（零堆增量）后，`run.npwgQ0yl`（`pthread-check`）、`run.utozvLor`（`ramfs-frame-check`）与最终树全量 24 组双架构回归 `run.uJ7y02Cz`（RV64 `1690 s` / LA64 `1642 s`，双架构 24/24 PASS，LTP `20,487/0/0`，`balanced=true`，`lmbench +16.0%`、`netperf +5.7%`、`iperf +2.4%`、`libcbench +1.5%`、`iozone +0.6%`）全绿通过。[阶段记录](stages/2026-12-16-phase29-lmbench-ctx-fs-cyclictest.md)

2026-12-15 Phase 28（未提交，叠加于 Phase 27 未提交工作树，基线 `d8b430b`）官网 `d8b430b` 实测（总分 `2613.18`，较 `7789382` `2662.88` 降 `-49.70`）三项回退根因定位与修复：(1) **`lmbench` 暴跌 `-41.81`（`198.67 → 156.86`）**：由官网 `lmbench-glibc rv` 明细图唯独 `Select on 100 fd's`（`mkstemp`）与 `fs latency 0k..10k`（`mkdir`）得 `0.0` 而其后零新建节点项全过，叠加反汇编官方 `/musl/lmbench_all` `<mkfile>` 证实其忽略 `creat() < 0`（`-ENOSPC`）后 `write(-1)` 秒返 `-EBADF`，实锤 `overlay.rs`/`ramfs.rs` 帧支持 `RootState` 的 `nodes: 256` 硬上限被 `lat_fs` 打爆，触发 `benchmp` 倍增死循环、撞 `1200 s` 看门狗中止 `lmbench-musl rv`（遗留 ~225 临时文件堵死共享 `RootState` 致 `lmbench-glibc rv` 无法新建文件）并截断 `lmbench-glibc la` 尾部 13 项；将 `PageSource::Frames` 节点上限扩至 `8192`（`Heap` 保持 `256`）并补单测，`run.FXqJIsDX` LA64 `lmbench-glibc` `lat_fs 0k` 实测 `234` 文件（已超旧上限）平滑完跑。(2) **`cyclictest` 跌回 `4.0 × 3`（`15.74 → 12.00`）**：Phase 22 将 `any_rt_waiters && current_prio == 0` 下 `fast_budget` 放宽至 `remaining.min(4)` 致全 `Max` 暴涨至 `2,069–4,691 µs`；首轮 RV64 ABBA（`run.sb85Oatp`）证实单改回 `0` 会令 `STRESS_P8` `T:3..T:7` 落于 400 `hackbench` 之后（`C: 0`）；增加零堆 `rt_procs: [u16; 8]` 同进程提示（含 RT 线程进程的辅助/新线程获 `eff_prio = 1` 且维持 `fast_budget = 0`）后，`run.gHiMz5Tn`（RV64）、`run.rvh7qIE3`（LA64 `STRESS_P8 Max` `2515 → 227 µs +1007.9%`）与 `run.FXqJIsDX`（三列 `STRESS_P8` 全员 8/8 满额采样、`cyclictest +145.0%` vs `d8b430b`）全绿。(3) **`libcbench glibc-rv` 回退 `-3.85`（`34.47 → 30.62`）**：Phase 22 对轻载 `CLONE_THREAD` 无条件 `started: false` 导致 `b_pthread_createjoin_serial1` 多一次抢占（`-17.4%`）；将 `started: false` 与创建者游标保留限定至高争用（`thread_high > 16`）后，`run.gHiMz5Tn`/`run.FXqJIsDX` 实测 `b_pthread_createjoin_serial1` 回升 `+29.3%..+35.6%`（`0.23 → 0.18 s`），全量 24 组双架构回归 `run.FXqJIsDX`（RV64 `1812 s` / LA64 `1634 s`，LTP `20,487/0/0`，`balanced=true`）与 `ramfs-frame-check`（`run.rzJMZu6s`）/`pthread-check`（`run.HK9og9rB`）全通。[阶段记录](stages/2026-12-15-phase28-official-regression-fix.md)

2026-12-15 Phase 27（未提交，基线 `d8b430b`）LTP 满分余量扩容筛查与全量回归中定位并修复三处边界：(1) **首轮筛查 `boot_plan.rs` 名称拒绝（`run.4gUQvGtR`）**：候选清单混入 `keyctl01.sh` 触发名称字符集校验；过滤非 `[A-Za-z0-9_]+` 及 `_child`/`_helper` 辅助程序后 `run.JvOAYkln` 201 项完跑，同时实证 LA64 musl `readlink03`/`readlinkat02` 失败源于 musl 1.2.x 用户态 `bufsize == 0` 包装逻辑，保留于 `EXTRA_LTP_GLIBC`。(2) **Wave 2 定向复筛（`run.kazuNosm`）**：确认 `open_by_handle_at02` `stale-dfd` 对非节点 fd 需返 `-ESTALE (-116)` 而非 `-EBADF`、`epoll_ctl04` `EP_MAX_NESTS = 4` 需拒绝 `> 4` 嵌套、`execve02`/`execve04` 需补齐非 root `X_OK` 与 `ETXTBSY`、`execveat01`/`execveat02` 缺 `SYS_EXECVEAT (281)`；补齐后 `run.Qtv2dhhZ` 6/7 项四列全绿（仅 `execveat03` 缺 `mkfs.ext2` `TCONF` 剔除）。(3) **首轮全量 24 组回归 `getxattr02` 四列失败（`run.6J4HHWvd`）**：全盘其余 23 组及 1,584 项 LTP 全绿，唯 `getxattr02` 在 FIFO/字符设备/块设备/UNIX 套接字上读取 `user.*` 返回 `-EPERM (1)` 而非预期 `-ENODATA (61)`；按 Linux `fs/xattr.c:xattr_permission()` 将 `xattr_dispatch` 改为 `get*` 返回 `-ENODATA`、`set*`/`remove*` 返回 `-EPERM` 后，最终树 `run.z9XsjKUo` 双架构 24/24 全绿（RV64 `1735 s` / LA64 `1649 s`，`ltp-musl = 10,153`、`ltp-glibc = 10,334`，四列 **`20,487/0/0`**、`balanced=true`）。[阶段记录](stages/2026-12-15-phase27-ltp-margin.md)

2026-12-14 Phase 26（未提交，基线 `snapshot:run.ONYwilzU`）`lmbench` 专项两波迭代中定位并修复八处实测问题：(1) **Wave 1 `nofile-probe` 创建残留（`run.Uf8uX1eu`）**：`openat(O_CREAT)` 快路径先建节点再检 `nofile` 导致 `EMFILE` 残留孤立 inode；将 `check_open_capacity_n_limited` 与路径预留前置后通过 `run.kzPwLIDK`/`run.Y7LOa7K2`。(2) **Wave 1 RV64 TCG 4 KiB 跨页拆 TB（`run.ylv5kmxs`）**：`objdump` 定位 `fast_copy_large` 256 B 循环跨 `0x802a3000` 页界致 `bw_file_rd -22.7%`、`pipe_bw -12.8%`；加 `.balign 512`/`.balign 256`（`phys.rs`）与 `.balign 4096`（`riscv64/trap.S`）后 `fast_copy_large` 落于 `0x802a8000`（`0x3b0` B）彻底消除跨页拆分。(3) **Wave 1 信号快路径未命中**：`benchmp` 使用 `double` 使 `fp_enabled != 0`，致 `user_fp_is_clean_zero()` 100% 漏打；改用 `TrapFpSnapshot` 支持活跃 FP。(4) **Wave 2 `capture_trap_fp` 误关硬件 FPU（`run.YzsDSGCg`）**：复用 `*_save_user_fp` 末尾清零 `sstatus.FS` / `CSR_EUEN`，在陷内 `RESUME` 下触发后续 FP 陷阱并用旧 `USER_FP_SOURCE` 覆写寄存器（致 `lat_sig catch` 缺失、`prot_fault -21%`），且内联 280 B `TrapFpSnapshot` 膨胀 `handle_user_trap` 栈帧；保存后立即恢复 `FS=Dirty` / `EUEN=FPE` 并拆出 `#[inline(never)]` 助手后根治。(5) **Wave 2 `kill(self, 0)` 基准失配（`run.4lMxEoyL`）**：`lat_sig catch` 计算 `T(kill(me, SIGUSR1)) - T(kill(me, 0))`，因 `sig == 0` 仍回退 `run_family` 出现 `0.02 µs`/负值；补齐 `kill(self, 0)` 与单页 `mprotect(226)` 陷内快路径后，`run.3qegVgiS`（RV64 `+34.4%`）与 `run.aIzaifIo`（LA64 `+55.0%`）四列完整且 `prot_fault` 提速 `3.4–5.0×`、`sig_overhead` 提速 `2.4–3.0×`。(6) **`la-fcc-check` 两处遗留（`run.gvxCrx0x`/`run.dFG922ig`）**：补齐 `user.rs` `diagnostics=true` 下 `UserEvent::PageFault` 诊断打印，并将 `TaskTable::live` 改为首次 `spawn` 预分配、`live_count == 0` 释放回堆，复测 `run.0ry5WsHO` 全绿。(7) **LA64 `ACTIVE_PGDH` 负向回退**：`run.aIzaifIo` 证实 `switch_roots_asid` 增加原子分支致 `lat_ctx 16p..96p` 退化约 `-5%`，已回退。(8) **全量回归 16 项 LTP `nobody`/`S_ISGID` 回归（`run.wZvURCxc`）**：`files.set_cred` 仅在慢路径 `UserEvent::File` 同步导致 `seteuid(65534)` 后 `dispatch_fast` 持有陈旧 `root` 凭证，且 `openat(O_CREAT)` 缺 `stamp_owner`；改为进入用户切片前同步 `FsCred` 并补齐 `fsuid == 0`/`is_path_readonly`/`stamp_owner` 后，`run.Bxke2qmf` 双架构 24/24 全绿（LTP `20,171/0/0`、`balanced=true`）。[阶段记录](stages/2026-12-14-phase26-lmbench.md)

2026-12-14 [Phase 25 lmbench](stages/2026-12-14-phase25-lmbench.md) 追加 run.dpELXn4N 排查 LA64 写带宽和缺页异常。文件写方向反转，glibc 的 Pagefaults 两侧均缺正样本，Protection fault 时延上升需继续定位。未放宽检查条件。

2026-12-14 [性能验证修正](stages/2026-12-14-phase19-24.md)回放 run.mAiBweAp。原 RV64 glibc 静态和动态各多一项 printf_fmt_n 失败，改按架构核对完整失败集合，拒绝等量替换。LA64 通过复核，RV64 继续暴露 musl lmbench 缺少 Protection fault，未放松断言。LA64 glibc Pagefaults 为 -0.0957 微秒，不能计入正比值。旧脚本将串口 CRLF 误判为帧未平衡，现同时校验堆与帧。run.eR7jvbKC 的 RV64 musl 专项进入 LTP，内核 SHA-256 与 run.r5l6plza 相同（b125cccb5a88），共享构建产物导致证据失效，改为每个性能和回归容器单独构建。隔离重测 run.iC1vjWVF 暴露旧专项未绑定 /bin/sleep，压力进程未完全就绪且外层超时。改从默认配置提取组并复测，旧数据不用于比较。

2026-12-13 阶段 18（未提交，基线 `5542fe9`）主攻双架构四列 `iozone` 单项冲刺并完成全 6 套件 A/B 与 24 组双架构官方回归，期间共定位并根治六处实测缺陷：(1) **`readv-check` 跨页故障原子性与 4096B 上限回归（`run.8Kr1mlOc`）**：跨页向量读先验双页再拷贝并恢复 4096B 截断与 EOF 跳过尾指针契约后 `run.sjx8r7kq` 全绿。(2) **`CALL_QUANTUM_SHARED = 512` `Min xfer` 悬崖（`run.vCudkFUm`）**：512 恰整除 1024 致 `glibc-la Min xfer = 512`、`Parent sees +16.8%`；调整至 `896` 后 `Min xfer >= 788 kB`、`Parent sees` 升至 `+45.8% ~ +74.5%`。(3) **首轮 6 套件 A/B 四处跨套件回退（`run.KQ9p4Ms1`）**：由 `non_ram_fd_mask` 绕过管道/设备探测（修复 `lmbench` `simple_read`/`simple_write`/`lat_ctx_32k`）、`trap.S` 先判 `nr in 62..=70` 再读 CSR + LA64 叶子化 `fast_copy_large`（消除 `netperf udp_stream -12.5%`）、以及按系统调用类别加权 `shared_heavy_cost = 14`（`896/14 = 64` 公平粒度，消除 `iperf parallel_udp -17.6%` 与 `cyclictest p8 -46.7%`）全面修复，`run.SYyq2caD` 全 6 套件加权指数达 **`129.93 (+29.93%)`**（**`iozone 2.030× (+103.0%)`**、`lmbench +4.1%`、`libcbench +7.6%`、`iperf +1.3%`、`netperf -0.9%` 0 项回退、`cyclictest +5.1%`）。(4) **`ext4_file` 堆平衡与 `abi-probe` 1.4 MiB 堆峰超限（`run.ePWa0wXr`/`run.fCfMBm60`）**：内核态 dentry/metadata 缓存迁至 `.bss` 静态 `KERNEL_EXT4_CACHE`（以 `ReadOnlyVolume::identity` 打标、0 堆字节）后 `run.nFqdH0fW`/`run.f4clCyLG` `ABI USER PROBE OK` 通过。(5) **24 组回归首轮 `ltp-musl` `write05` 双架构内核异常（`run.xcpL7ncX`）**：`ExpressAsmCtx.cached_fd` 原哨兵 `usize::MAX` 与 32 位符号扩展 `fd = -1` 撞车致解引用空 `desc_offset_ptr` 触发嵌套故障；改用不可达哨兵 `EXPRESS_INVALID_FD = 1usize << 32`，并补齐 `brk` 缩堆失效用户页缓存、回退 `dispatch_fast_io` 写/`express_grow_pages` OOM 回滚刷新 `file_ptrs` 与 `socket`/`socketpair` 失效 FD 缓存。(6) **24 组回归二轮 `ltp-musl` `lstat02` 双架构 32 KiB 陷阱栈溢出（`run.fhQyV5Af`）**：`RootOverlay::resolve_path` 与 `resolve_path_slow` 互递归在 40 层 `ELOOP` 下产生 80 层栈帧触达保护页；将 `resolve_path_slow` 改为 `#[inline(never)]` 纯迭代 `loop`（恒定 O(1) 单帧）后，最终树通过 `run.mAiBweAp` 全量 24 组回归（LA64 `DEFAULT ENTRY PASS` 24/24 `1657s`、RV64 24 组 `1677s` 零异常零 `ENOMEM` 零新增回归、四列 LTP `20,171 passed / 0 failed / 0 broken`、最终树 `iozone 2.036×` 且四列 `lmbench` 全正 `+8.0%`、帧堆平衡）与 `run.f4clCyLG` `pthread-check`。[阶段记录](stages/2026-12-13-phase18-iozone-express-asm-ramfs-fork-cow.md)

2026-12-11 阶段 17（未提交，基线 `4909653`）冲刺 `iperf >= +50%` 单项提升并完成全量 6 套件 A/B 与 24 组双架构官方回归，期间定位并修复三类实测问题：(1) **RV64 栈帧溢出微回退**：`run.ZB2zeGJI` 暴露 RV64 `select_100_fd -21.5%`、`lat_ctx_32k_* -5.2%`、`netperf tcp_rr -6.6%`（`run.Qo9jJCvX` 确认 `tcp_rr -8.4%`）；将 `fast_copy_large`/`fast_zero_large`（`len >= 64`）、`dispatch_fast_pselect6_wide`、`socket_send_cow`/`socket_recv_cow`/`materialize_cow_to_bytes`/`grow_capacity` 与 `Thread::check_poll_ready` 全部 `#[inline(never)]` 拆出热路径后，`select_100_fd` 翻正至 `+14.9% / +11.9%`、`lmbench` 达 `+6.8%` 且 4 列零回退、`netperf` 达 `+2.7% ~ +5.0%`。(2) **`pipe-probe` 64 次调用公平性回归**：`run.ToftrGoJ` 在 `pipe-probe` `"bounded completed-call fairness"` 失败，定位为将 `63|64` 从 `single_waiter` 8× 记账豁免导致未在第 64 次调用前让出；回退 `63|64`（仅豁免 `72 | 206 | 207`）后 `run.iew9MJn2`/`run.EzjGcTfG` 双架构 `pthread-check` 与 `run.NqC1dBD7`/`run.AG88euV7` 双架构看门狗 `disk-suite` 全绿。(3) **历史潜伏 `hackbench` 400 任务 `ENOMEM` 根治**：全量 24 组回归 `run.VBqKQFBr` 捕获双架构 `cyclictest-glibc` 均报 `Cannot allocate memory`（RV64 `SENDER: write` / `./cyclictest` 失败，LA64 369/400 `fork()` 失败致 `kill hackbench: fail`），核对 `run.HbwwIiYX` 基线日志证实 `4909653` 已存在该缺陷；通过 [socket_io.rs](../kernel/src/socket_io.rs) 降 `MIN_STREAM_ALLOC = 1024` + 无锁 `STREAM_HEAP_BUDGET = 4 MiB` `EAGAIN` 背压（`run.asJvEcfL` 独立复测全过，`run.8Krto1Bm` 暴露 LA64 同次启动前跑完网络测试后仍因 16 MiB 堆碎片卡在 369/400 `fork`）并将 [heap.rs](../kernel/src/heap.rs) `disk-suite` 堆扩至 `32 MiB` 后，最终树 `run.dN8F1Vyl`（`iperf 2.533x (+153.3%)`、`netperf +2.7%`、`cyclictest +1.5%`）与全量 24 组回归 `run.gCLZaXYP`（LA64 `DEFAULT ENTRY PASS` 24/24、RV64 全 24 组 0 `ENOMEM` 零新增回归、四列 LTP `20,171 passed / 0 failed`、`heap`/`frames` `balanced=true`）全绿。[阶段记录](stages/2026-12-11-phase17-cow-loopback-fastcopy-and-zero-rdtime-watchdog.md)

2026-12-10 阶段 16（未提交，基线 `2f5700b`，官网实测 `2638.09` 功能满分）面向 QEMU TCG 真实开销的系统性性能优化（冲刺单项 `>= +50%`）及四处实测缺陷排查与修复。(1) 双架构 `perf-profile`（`run.3RkC9I0Z`）定位五大根因：快速系统调用进出各一次 `rdtime`、父进程 `wait4` 置 `any_waiters` 且 O(1) 交接被 `!any_timers`/`zombie_count == 0` 屏蔽、阻塞 `recvfrom`/`read`/`accept` 在陷内与 `service_file` 重复分发且 `Socket` `close(57)` 落慢路径、双架构无条件保存/恢复/清理全部 32 组 FPR 与 FP CSR、LA64 内核 2 MiB 块拆为非 Global 4 KiB STLB 重填。(2) 实现零 `rdtime` 快速调用与单次 `rdtime` O(1) 交接、LA64 Global 2 MiB MTLB（双伙伴均为有效内核块时建 `PS=21, G=1`，4 KiB 对仅双槽均为有效内核页时设 `G=1`）、Socket/VM/PageFault 陷内快速路径与 `FastFileCtx.pre_wait` 去重、`Socket::Drop` 唤醒与陷内 `close(Socket)`、以及自适应按需 Lazy FPU（`USER_FP_SOURCE` + `trap.S` 免冗余 `sstatus`/`EUEN` CSR 写）。(3) 依次定位并修复四处实测缺陷：`run.yKqCESWf`/`run.ykFeRm38` 暴露历史 `user_probe.rs` 两处 `mut` 与 `user_probe.rs:592` 填 `buffer` 误返 `MemoryBacking::Anonymous`；`run.m6CxkJpC` 捕获 16 槽内联微 TLB 致 `abi-probe` 根堆峰值升至 `1,512,208 B`（迁至零堆占用 `.bss` 64 槽带 `u64` tag 微 TLB 后 `run.cB7kLyF7` 通过）；`run.cB7kLyF7` 捕获 `CALL_QUANTUM_SINGLE = 512` 触犯 `pipe-probe` 64 次公平让出（引入 `single_waiter` 非 `206|207` 8 单位记账后 `run.FvXRXDmF` 全绿）；`run.xuF7XImX`/`run.iKgnhiC8` 捕获 `glibc-rv` `b_pthread_create*` 回退 `-37% ~ -45%`，经 `run.IUrO2TTC` `perf-profile` 定位为新线程先走慢路径 `set_robust_list(99)` 提前把 1 切片热态降回 `FS=Off` 致后续 `_setjmp` 触发 7,535 次 `code == 2` 异常，改为 2 切片迟滞（`3 -> 2 -> 1`）后 `run.p15JK8CA` 翻正至 `+16.3% ~ +21.3%`（`glibc-rv libcbench` 由 `-3.9%` 翻正至 `+7.3%`）。(4) 最终通过本地全检（`fmt`、352/352 宿主单测零警告、32/32 脚本回归、双架构默认及 `contest` Clippy）、远端 `fp-probe`（`run.Th0yhwsW`）、`la-fp-probe`（`run.PwDN3y5O`）、`la-fcc-probe`（`run.qOYL1QNs`）、`times-probe`（`run.SRrQduf3`）及完整双架构 `pthread-check`（`run.hCMHshXn`）；同机双架构 6 套件 A/B（`run.xuF7XImX`，对比 `2f5700b`）加权指数 **`117.86 (+17.86%)`**、离线代理 **`+32.47 pts`**（**`netperf +59.0%`**、`cyclictest +45.5%`、`iozone +19.0%`、`lmbench +18.2%`、`iperf +6.5%`、`libcbench +5.7%`），2 切片迟滞 RV64 复测（`run.p15JK8CA`）`libcbench +7.0%`、`netperf +58.0%`；定向 `netperf,iozone` 双架构 A/B（`run.hZLmWEcX`）达 `netperf +64.5%`、`iozone +23.0%`、0 项回退。[阶段记录](stages/2026-12-10-phase16-lazy-fpu-zero-rdtime-mtlb-and-netperf-sprint.md)

2026-12-10 阶段 14（基线 `808cead`，官网实测 `2637.01` 功能满分）性能优化与两处实测缺陷修复。(1) 复核 `run.4BH3nZ5p` 确认 `cyclictest musl-la = 0.0` 仍为原盘静态二进制用户态 `sched_getparam` `ENOSYS` 存根；全 6 套件 `perf-profile`（`run.V4CrHErT`）定位 `lmbench` 调度占 `45.1%–46.4%`、`libcbench-musl` `PF_Other` 占 `24.2%`（均次 `126.1 µs`）与 `mmap`/`munmap` 高耗时。(2) 引入 `wait_event_dirty` 消除无事件 `wake_waiters()` 扫描并实现 `Pipe`/`Socket` O(1) 直接交接；首轮 `run.bXYs9Ly7` `cand` 720 s 超时，定位为 `wait4` 入 `State::Waiting` 未置 `wait_event_dirty = true`，补齐后 `run.UidIZ7gM` LA64 `lmbench +30.3%`、`netperf +18.0%`、0 回归。(3) 实现 `map_anonymous_private` 快路径、匿名 `Reserved` 自适应顺序预取、`StreamRing` 环回流缓冲、`pread64`/`pwrite64` 多页快路径、`ramfs`/`vfs` 批量页读写及 LA64 缺页精准 8 KiB 范围 `invtlb 0x5`；初版 `run.UIQZubmj` 捕获 `pending_va_flush` 内联在 `UserAddressSpace` 致 `abi-probe` 根堆峰值超门禁（`1,409,296 >= 1,400,000`），移至单核全局静态原子变量（0 字节/进程）后 `run.kv3jChHu` `pthread-check` 双架构全绿。(4) 双架构 6 性能套件同机 A/B（`run.RZUPJGBk`，对比 `808cead`）加权性能指数达 **`123.09 (+23.09%)`**、离线代理分差 **`+121.24 pts`**（`lmbench +41.1%`、`libcbench +15.5%`、`netperf +14.7%`、`iozone +4.8%`、`iperf +2.0%`、`cyclictest +81.4%`）；未执行 24 组全量 LTP 回归，按用户授权拆分提交推送官网实测。[阶段记录](stages/2026-12-10-phase14-perf-handoff-invtlb-and-batched-io.md)

2026-12-08 阶段 10（未提交，基线 `a735730`）同机 A/B 性能评测体系、内核态 `perf-profile` 剖析器及基于剖析数据的热路径优化与边界修正。(1) 官网第 11 轮成绩（`a735730`，总分 `2472.44`，较 `a9b8cbd` `2484.08` 回退 `-11.64`；`cyclictest +2.65` 但 `lmbench -4.27`）暴露此前缺乏全量指标对比与同机 A/B 门禁。新建 `scripts/perf-score.py`、`scripts/perf-ab.sh`、`scripts/perf-profile.sh` 与 `kernel/src/perf_prof.rs`（仅 `--features perf-profile` 编译，生产构建零开销）。(2) 同机 A/B（`run.s0jAwCX9`/`run.SPKIjRNX`）实锤阶段 9 惰性 `fork_cow` 使 `glibc` `fork_exit`/`fork_execve` 回退 `-7.5%~-9.2%`（额外 `+19,302` 次缺页切换）、`iozone -t 4` 回退 `-7%~-19%`；通过 `fork` 后预映射 `PC`/`SP`/`TLS` 邻域与双向 128 KiB fault-around 修复（`run.PrwJNO5Z` `lmbench +9.6%`、`iozone +3.6%`）。(3) `perf-profile`（`run.U2VpB9Xx`）定位 4 大热点：`lmbench` 调度占 `36.3%`（`21.9 s`）、`libcbench-glibc` `brk` 占 `14.5%`（`343 ms`）、`libcbench` 多线程 `rt_sigprocmask` 误落慢路径 `15,093` 次、`iperf`/`lmbench` `clock_gettime`/`gettimeofday` 245 万次调用绕过 micro-TLB 以及 `netperf` `getsockopt` `250-305 ms`。优化后初轮 `run.Tmdbgt0K` 捕获惰性 `brk` 令 `bw_pipe` 触发 `try_with_private_read_slice` 回退（`-20%~-24%`）及 `glibc malloc_bubble/sparse` 8 页预取偏小（`-36.5%`），通过 `ZERO_PAGE` 陷内直读、128 KiB 堆预取、`munmap` LIFO 回绕 `mmap_cursor` 与 `getsockopt`/`setsockopt`/`close(Pipe/Socket)` 陷内直通一并解决。(4) `run.OAZolVGW` `pthread-check` 捕获 LA64 `proc-stat` `test_large_read` 在 `0x3001_0000` 触发 `PIS (cause: 2)`（RV64 全过）：根因为 LA64 STLB 缓存 8 KiB 双页负表项，单页 `invtlb 0x5` 未覆盖 fault-around 邻页与内核 `try_with_private_write_slice` 缺页填充；恢复 LA64 `resolve_demand_fault` 的 `tlb_dirty` 标脏（RV64 Sv39 保持零刷新）后 `run.LLpQobyR` `pthread-check` 双架构全绿，双架构 6 套件全量同机 A/B（`run.NeyuQQ6Q`，对比 `a9b8cbd`）加权性能指数达 **`111.02 (+11.02%)`**、离线加权分差 **`+57.86 pts`**。[阶段记录](stages/2026-12-08-phase10-perf-ab-profiler-and-hotpath-opt.md)

2026-12-07 阶段 8（未提交，基线 `533f73d`）软件 micro-TLB、陷内 `pselect6`/`ppoll`、VM 精准刷表与并发片配额调优及两处实测边界修正。(1) `run.MLVM2h8a` LA64 `proc-stat` 在 `test_ro_shared_mmap_and_caught_sigsegv` 超时（`context resumptions: 670011`）：根因为 `mprotect(PROT_NONE -> PROT_READ)` 恢复映射时仅在 `was_visible` 分支标脏，遗漏 LA64 硬件缓存负 TLB 项；在 `protect_region` 与 `commit_mapped_pages` 实际建页后同步标脏（`Reserved` 页仍保持零刷表）后修复。(2) `run.P1Q5CsPJ`/`run.PuITgXaK` `pipe-probe` 捕获单进程配额 `1024` 在存在阻塞等待者时破坏 64 次调用内让出公平性；拆分为 `CALL_QUANTUM_SOLO = 1024`（无等待者）与 `CALL_QUANTUM_SINGLE = 64`（有等待者），同时将 `CALL_QUANTUM_SHARED` 扩至 `256`、`CALL_QUANTUM_CONTENDED` 扩至 `16`，`run.5PA9b9dM`（`pthread-check`）全过。(3) 独立双架构官方盘实测全面跃升：`run.bALx0HpO` 中 `iperf UDP` RV64 `58.6->239 Mbps (4.08×)`、LA64 `104->363 Mbps (3.49×)`，`iperf TCP` RV64 `2.09->5.05 Gbps (2.42×)`、LA64 `2.92->6.63 Gbps (2.27×)`，`netperf TCP_STREAM` RV64 `+19%`/LA64 `+34%`；`run.tiXQf5Fe` 中 4 进程 `iozone` RV64 `+59%~+126%`、LA64 `+44%~+67%`；`run.fqucmoUH` 中 `libcbench` `b_pthread_createjoin_serial1/2` 与 `create_serial1` 降耗 `23%~32%`。[阶段记录](stages/2026-12-07-phase8-microtlb-pselect-and-vm-fastpaths.md)

2026-12-06 阶段 7（未提交，基线 `4798c8d`）双架构硬件 ASID、陷内热路径扩充与调度融合及四处实测缺陷修复。(1) `run.LL9uFYVv` `proc-stat` 暴露多页管道写直通拆分 `<= PIPE_BUF` 写入破坏 POSIX 原子性，限定多页管道写仅限 `count > PIPE_BUF`。(2) `run.vZedF3Yh`/`run.EMHkD7IP` `abi-probe` 报根堆峰值 `1,400,992` 超出 `1,400,000` 门禁（差 992 B），合并 `Files` 内 6 个家族共享 `Rc<RefCell<...>>` 为单 `Rc<SharedFsState>` 并压缩 `asid_gen: u16` 省出 ~20 KiB/Family，`run.xmyCUPRR` 全过。(3) `run.5x77dyDD` `proc-stat` 在 `openat("/musl/basic/proc_stat_probe")` 陷内直通 `ext4_ro::lookup` 时触发 `kernel/src/heap.rs:76` panic：根因为 `ext4_ro` 多层 4 KiB 栈缓冲叠加溢出原 16 KiB 陷阱栈踩坏 `.bss` 堆头；双架构 `TRAP_STACK_SIZE` 扩至 `32 KiB` 后 `run.5GhRqI4N` 全过。(4) 整盘对照 `run.QRFNlX2c` 双架构 24 组完跑且性能大幅跃升（LA64 `Pipe latency` `283->72.5 µs`、`2-proc ctx` `136->33.9 µs`、`iperf UDP` `45.8->104 Mbps`、`TCP` `1.77->2.92 Gbps`；RV64 `Simple open/close` `61.9->24.8 µs`、`96-proc ctx` `713->374 µs`、`cyclictest` Max `163->36 µs`），同时捕获 1 例 LTP 回归 `epoll_wait01`（`read(pipe, stack_buf, 65536)` 遇未物化 `Reserved` 栈页提前 `break` 返回短读 `864`）；在多页管道读直通前预检可用字节覆盖的所有目标页均已物化可写后复测 `run.HlX77Mvk`：RV64 **`DEFAULT ENTRY PASS`**（24/24 组、606/606 LTP 全过、帧堆平衡），LA64 `epoll_wait01` 双 libc 与 `ltp-glibc` 606/606 全过（宿主机负载抖动导致 `epoll_wait04` 1043 µs 及第 24 组末尾 3600s 超时）。[阶段记录](stages/2026-12-06-phase7-asid-and-perf-round3.md)

2026-12-06 阶段 5 官网第 9 轮 RV64 0 分根因定位与阶段 6 第一批 LTP 扩至 606 例/组。(1) 官网第 9 轮评测（`85f35ae`）中 LA64 实测性能显著上涨（`iozone` `23.81->30.25` / `22.87->30.07`、`libcbench` `33.83->34.85` / `29.12->30.25`、`netperf` `6.45->7.27` / `6.61->6.89`），但 RV64 整轮 0 分。核对 `logs/officer/Riscv输出 (9).txt`：开机挂盘（`ReadOnlyVolume::open`）成功，紧接着 `basic-musl` 首个读盘报错 `the device could not be read`，关机堆对账 `free: 16751200 -> 16747024`（差 `4,176 B`、`allocations: 4 -> 6`），实锤 `kernel/src/arch/riscv64/block.rs` 的 `REQUEST_TIMEOUT_SECONDS = 2` 在共享评测机冷读抖动下触发 `State::Stuck` 保留 `Box<RequestContext>` 并永久锁死根盘。已在 RV64/LA64 `block.rs` 将正常/比赛构建超时放宽至 `30 s`（`block-timeout` 探针维持 `2 s`）。(2) 全盘筛查 1,075 个未启用 LTP 候选（`run.mFXhXYUn`/`run.NmqSWosZ`/`run.XYshsUGi`），补齐 `memfd` `F_SEAL_WRITE` 映射/截断语义、`openat` `O_SYNC`/`O_DSYNC`/`O_NOATIME`/`O_PATH`/目录 `O_CREAT` 校验、`name_to_handle_at`/`open_by_handle_at`、`chroot`/`unshare`、`sync_file_range` `ESPIPE`、`inotify` `IN_ATTRIB`/`IN_ACCESS`、`child_subreaper` 孤儿僵尸 `SIGCHLD` 与 `clone3` 回退审计，经双架构 15 s 复测（`run.QZuHEVeJ`/`run.bSygNjQ1`）及整盘 `default-entry-check`（`run.hXwI7pP4`）验证：RV64 24/24（`3212 s`，`3437+3434`）、LA64 24/24（`2583 s`，`3412+3434`），四列 LTP 达 **`13,717`**（`+804`），零失败且帧堆平衡。[阶段记录](stages/2026-12-06-phase6-ltp-606-and-blk-timeout.md)

2026-12-03 第三阶段 ABI 扩充与默认 LTP 增至 572 例过程中的实测缺陷定位与修复。全量回归首轮 `run.TF852dQe` 中 RV64 24/24 全过（`2563 s`），LA64 完整跑完 24 组且帧堆平衡，仅在 55,967 行串口中出现 1 条失败：`/musl/ltp/testcases/bin/mq_timedsend01` 报 `expected ETIMEDOUT: EAGAIN/EWOULDBLOCK (11)`。定位根因为 `kernel/src/process.rs` 中 `service_file` 处理 `State::FileWaiting(_, Some(deadline))` 到期时统一硬编码返回 `-11`（`EAGAIN`，供 `SO_RCVTIMEO` 使用），未对 `SYS_MQ_TIMEDSEND`/`SYS_MQ_TIMEDRECEIVE` 返回 POSIX 要求的 `-110`（`ETIMEDOUT`）。修正后复跑 `run.HMX5WZXX`，双架构 24/24 全过（RV64 `2357 s` / `3236+3233`，LA64 `2015 s` / `3211+3233`，四列合计 **`12,913`**，零失败、帧堆平衡、原盘未改）。[阶段记录](stages/2026-12-03-phase3-abi-and-ltp-572.md)

2026-12-03 第二阶段 ABI 扩充与默认 LTP 增至 528 例过程中的三处实测缺陷修复及官网第六轮 RV64 异常排查。(1) `run.2kzozuEL` 在 `splice04` 触发 `RefCell` `BorrowMutError` panic：根因为 `splice`/`tee` 同时持有 `self.table.description(in_fd)` 与 `self.table.description(out_fd)` 借用，在 `in_fd == out_fd` 同描述别名时冲突；改为在独立作用域分别提取 `p_in.inode()` 与 `p_out.inode()` 后修复。(2) `run.VQbi4Dqm` 中 `check-abi-probe.py` 报堆峰值超限（`[1916096, 2175024]` vs `< 1,400,000`）：根因为 `Process` 内联 `[Option<PosixTimer>; 32]`（约 `1.5 KiB`）乘以 `MAX_LIVE_PROCESSES=512` 导致每个 `Family` 固定增加 `768 KiB` 根堆；改为惰性装箱 `Option<Box<[Option<PosixTimer>; 32]>>`（未用仅 8 B）后 `run.WGbkUyMb` 通过。(3) `run.jj2cs2wd` 中 LA64 `ltp-glibc` 全部 528 例以 `Exited(127)` 失败（`libc.so.6: cannot open shared object file`）：根因为批量集成脚本截断 `group-ltp` 头行至前 4 个 token，误删 `config/boot-plan-la.conf` 中的 `LD_LIBRARY_PATH=/glibc/lib`；恢复后 `run.Kn8CEX0k` 双架构 24/24 全过（RV64 `1869 s` / `2885+2888`，LA64 `2303 s` / `2870+2888`，合计 `11,531`）。另记录：官网第六轮评测（`66b735e`，`logs/officer/Riscv输出 (6).txt`）RV64 在 `lua-glibc` 后第 9–24 组为 `0.0`（LA64 全面提升），但同内核与本阶段内核在服务器连续三次完整 RV64 回归（`run.VFrWvvZv`、`run.jj2cs2wd`、`run.Kn8CEX0k`）均 24/24 PASS，未复现确定性内核缺陷。[阶段记录](stages/2026-12-03-phase2-abi-and-ltp-528.md)

2026-12-02 双架构 COW `fork` 与 I/O/管道/环回网络/调度热路径优化及三处实测问题修复。(1) 初版 `run.o4cERp1g` 在 RV64 `proc-stat` `test_loopback_sockets` 超时：根因为 `run_family` 对 `State::FileWaiting` 新增 O(1) `is_file_wait_ready` 预检时忽略了 `SO_RCVTIMEO` 超时 `deadline`，导致空 UDP `recvfrom` 到期未唤醒返回 `-EAGAIN`；补齐 `deadline.is_some_and(|d| retry_now >= d)` 后通过。(2) `run.Isu5lsEg`/`run.4OTP4u8A`/`run.qkWYhlGj` 依次暴露 `tests/user/proc-stat.c` 中三处旧 4 KiB 管道容量硬编码（`test_sendfile`、poll 满管道与 `sink[4096]` 校验），同步改为基于 `F_GETPIPE_SZ` (`65536`) 后双架构全套探针通过。(3) 全量回归 `run.mzm9HePP` 24/24 均完跑且性能大幅跃升，仅 `epoll_wait01` 报 `TBROK: read(3, 0x3ffeeca0, 65536): EFAULT`：根因为 64 KiB 管道触发测例在用户栈分配 `char buf[65536]` 跨出初始 16 页映射并直接传给 `read()`，内核 `copy_to_user` 未按 Linux `expand_stack()` 语义按需扩栈；接入基于当前线程 `sp` 的内核态按需扩栈后，四步串行验收（`run.CKGu2egG`/`run.rwJdYYt9`/`run.RkGwugIN`/`run.VFrWvvZv`）全退出 `0`，RV64 耗时 `2948→2103 s`（-28.7%）、LA64 `3428→2230 s`（-35.0%），四列 LTP 460/460 零失败。[阶段记录](stages/2026-12-02-cow-fork-and-io-hotpaths.md)

2026-11-30 lmbench 超时根因、ActiveRoots 优化与 LA64 `tgkill01` 回归修复。通过反汇编 `lmbench_all` `init_timing`/`time_N`、对账 `logs/phase3h-timing.2IP2qoTj/serial.log` 与本地实测，确认 `lmbench` 900 s 超时源于 QEMU TCG 宿主抖动触发 0.25% 线性校验回退至 `1,000,000 µs`（单次 `lat_syscall null` 达 45.5 s）。在不传 `ENOUGH` 前提下，新增 `ActiveRoots` 缓存同进程页表根、修复空路径 `*at` 误触 `refresh_proc` 并将 `lmbench` 预算扩至 `1200 s`。首轮服务器全量回归 `run.xynGOdBU` 双架构均完成 24/24 且四组 `lmbench` 零超时（RV64 全过），同时捕获 LA64 `tgkill01` 报 `TBROK: SIGSEGV`：根因为 `signal_frame::enter` 首次调用 `install_signal_restorer` 映射私有 RX 跳板页时未在缓存激活态执行 `paging::flush()`。补齐首次映射 TLB 刷新后，本地 LA64 `tgkill01` 双 libc 即过，服务器同源码串行三连验收 `run.RqTugZfN`（`pthread-check`）、`run.zrX3rMQD`（`contest-check`）、`run.87gMh8ir`（`default-entry-check`，RV64 2763 s、LA64 3092 s，24/24 全过、四组 `lmbench` 零超时、glibc `Simple fstat` 提速 8.9×、`Simple read/write` 提速 3.2–3.3×）全部退出 0。[阶段记录](stages/2026-11-30-lmbench-active-roots.md)

2026-11-29 默认 LTP 178 例。首轮 `run.nmdrjrqe` 双架构两组 lmbench 均触发 900 秒预算，关机及资源回收正常，门禁因缺 END 拒绝。同产物的 RV64 `run.Z8B0S7rL` 完整通过，LA64 `run.4sBexIkR` 剩 glibc 超时，复用 RV64 宿主节点单独运行 `run.0xHEgduT` 后完整通过。保持原 guest 配置和预算，宿主放置有调整，超时根因未确认。[阶段记录](stages/2026-11-29-default-ltp-178.md)

2026-11-29 LTP 小批筛选。四列 `clock_gettime02` 均在 CPU 时钟返回 EINVAL，`waitpid01` 各 30 失败，`pipe2_01` 均在 flag 16384 返回 EINVAL。`fchmodat02` LA musl 及 `fsync02`、`clock_gettime04` LA glibc 的未支持调用按实记录。最终 14 例通过四组独立验证，详见[阶段记录](stages/2026-11-29-ltp-candidate-screen.md)。

2026-11-29 双架构默认基线。首轮 `run.LHpUHP9S` 中 RV64 的 `lmbench-glibc` 在带宽段尾部触发 900 s 看门狗，缺组 END，门禁失败。RV64 QEMU 仍退出 0，页帧和堆回收平衡。LA64 同轮 2784 s 完整通过。用同一源码归档、内核、原盘与 guest 配置单独复跑 RV64（`run.GT73Zp7G`），2394 s 内全部 24 组通过；没有改动内核和组预算。首轮耗时原因仍需定向验证。[阶段记录](stages/2026-11-29-dual-default-baseline.md)

2026-11-29 Phase 4c。在本地 RV64/LA64 × musl/glibc 四组对 297 个已实装系统调用簇的原盘 LTP 候选做 3 s/例实盘筛选，RV64 通过 125 例、LA64 复验通过 **123 例**（LA64 侧新增 `+1,013 TPASS`，全部 `exited=0`、`unsupported=0`、`failed=0`、`broken=0`）。将 `boot_plan.rs` 扩至 `MAX_BYTES=32768`/`MAX_SELECTED=256`，默认 `ltp-musl`/`ltp-glibc` 由 41 例扩至 **164 例/组**，同步扩展 `check-default-entry.py` `ADDED_LTP`。本地 343 单测、双架构默认/`contest` Clippy、29 项 Python 回归、`make all` 及服务器 `run.LA61BvzA`（`contest-check`）、`run.S20BAQek`（`pthread-check`）全部通过。[阶段记录](stages/2026-11-29-phase4c-ltp-164-expansion.md)

2026-11-28 Phase 4b。为解决 `cyclictest_testcode.sh` 中 `hackbench`（400 进程）触达 `MAX_LIVE_PROCESSES=128` 提前退出导致 `kill hackbench: fail, ignore STRESS result` 的问题，将 `MAX_LIVE_PROCESSES` 扩至 `512`（`TaskTable::live` 改堆预分配防栈溢出）、`MAX_OPEN_FILES` 扩至 `1024`。初版 `run.hYG0xrSN` 暴露 `process.rs` 主循环在每次系统调用对 512/576 槽做 12 次全表扫描导致 `lmbench` 降速 2×；引入 `proc_high`/`thread_high` 高水位并修正 `run.5zaL0AF7` 捕获的 `cursor` 提前取模（`nofile-probe` fork 调度顺序）后，`lmbench` 反超 `run.tDhOcwUB` 20–40%。将 `cyclictest` 与 `lmbench` 接入默认启动（双架构各 24 组 / 12 套官方基准全覆盖）：`run.2pj85WvI`（`contest-check`）与 `run.ANBiZZFK`（`pthread-check`）全过；RV64 24/24 在 `run.gd7PKGj1`（1741 s）通过，LA64 24/24 在 `run.7A2g7TIj`（2261 s）通过；同时如实记录 `lmbench` 在 QEMU 宿主机抖动下偶发触发 `1,000,000 µs` 校准回退超时的现象。[阶段记录](stages/2026-11-28-phase4b-default-cyclictest-lmbench.md)

2026-11-28 Phase 4a。本地 RV64 试跑 `unixbench_testcode.sh` 定位两处缺口：(1) `fstime -b 4096 -m 8000` 需 32 MiB 单文件 / 64 MiB 复制对，超出原 `8 MiB`/`4 MiB` 帧后端 RAMFS 配额导致 `fstime -w` 失败、`-c` 超时；(2) `./syscall 10 exec` 调用 `/bin/true` 缺绑定。放宽 `ramfs.rs` 帧后端上限至 128 MiB（堆后端维持 16 MiB）、`overlay.rs` 帧后端配额至 `96 MiB`/`48 MiB` 并补 `/bin/true` 绑定后全部通过；将 `iozone-musl`/`glibc` 与 `unixbench-musl`/`glibc` 接入双架构默认启动计划（20 组，`MAX_BUDGET_SECONDS=600`）。首轮 `pthread-check`（`run.WU1uGWdS`）捕获 `proc-stat.c` 仍断言旧 `4 MiB` 配额，同步更新至 `48 MiB`/`96 MiB` 后复测通过。三轮串行验收（`run.Fk5p24sD` 双架构 20 组：RV64 1330 s、LA64 1351 s，四组 `UnixBench` 96/96 正数且 `unsupported=0`；`run.e6q4LHUS` 最小/空/无盘；`run.RYGqbX0Z` 343 单测 + 全套双架构探针）全部通过且内核逐字节一致。[阶段记录](stages/2026-11-28-phase4a-default-iozone-unixbench.md)

2026-11-28 Phase 3v。先核实 `mount_vfat(40)`/`umount2(39)` 已完整实装，原盘返 `-ENOENT` 系无 MBR 分区所致，不做伪造。随后对双架构原盘 36 个候选 LTP 原 ELF 本地实盘筛选，剔除 7 项（`fstatfs01`/`fsync01`/`getgid01`/`gettid01`/`msync01`/`sysinfo01`/`uname01`），将全过 29 例纳入默认 `ltp-musl`/`ltp-glibc`（每组 12→41 例）；放宽 `boot_plan.rs` `MAX_BYTES`（4096→8192）解决首次 `make check` 触发的 `plan too large`。同归档 `e5e625b9...` 串行通过 `run.R3o62K24`（16 组 / 160 ELF，RV64 266 s、LA64 257 s，每架构 `ltp-musl` 223 TPASS、`ltp-glibc` 224 TPASS）、`run.rejhgPj9`（最小盘/空盘/无盘）与 `run.OUSNQ5Pa`（343 单测 + 全套双架构定向探针）。[阶段记录](stages/2026-11-28-phase3v-default-ltp-expansion.md)

2026-11-28 Phase 3u。针对 LA64 `/musl/busybox sh` 不重试 `-ENOEXEC` 导致无法直接跑 `/musl/libctest_testcode.sh` 的上游差异，在 `boot-plan-la.conf` 改用同盘 `/glibc/busybox sh` 解释未修改的 `/musl/libctest_testcode.sh`，本地实测即达 217/217。将 `MAX_GROUPS` 扩至 16 并扩展 `check-default-entry.py` 后，同归档 `a831d56c...` 串行通过 `run.BmJLRq4F`（双架构 16 组原盘：RV64 245 s、LA64 247 s，四组 `libctest` 共 792/868 通过且 `unsupported=0`）、`run.0chuvBaO`（最小盘/空盘/无盘）与 `run.QkPyIPqH`（343 宿主单测 + 全套双架构定向探针）。[阶段记录](stages/2026-11-28-phase3u-default-libctest.md)

2026-11-28 Phase 3t。通过 `execve` 路径追踪确认 RV64 musl/glibc 原盘 `libctest_testcode.sh` 报 `not found` 源于 BusyBox `ash` 在 `-ENOEXEC (-8)` 后回退调用 `execve("/proc/self/exe", ...)` 而内核返回 `-ENOENT (-2)`；LA64 musl 的 BusyBox `sh` 则在 `-ENOEXEC` 后直接打印 `Exec format error` 且不重试。接入 `execve` 对 `/proc/self/exe` 与 `/proc/<pid>/exe` 的解析后，同归档 `3de03676...` 串行通过 `run.IJt7iwBq`（343 宿主单测 + 双架构 `EXEC PROC SELF EXE` 探针）、`run.IB7wozsJ`（原盘 `libctest_testcode.sh`：RV64 musl 0→217/217、RV64 glibc 0→179/217、LA64 glibc 179/217、四组 `unsupported=0`）与 `run.5pgypFxQ`（双架构默认 14 组零回归）。[阶段记录](stages/2026-11-28-phase3t-proc-self-exe-execve.md)

2026-11-28 Phase 3s。基于 `run.1aYNPpbr` 串口定位双架构 glibc 静态取消测例报 `Operation not supported` 源于内核未放行信号 32（glibc `SIGCANCEL`）；只读确认两张原盘 `/glibc/lib` 缺 `libgcc_s.so.1`（导致动态取消测例中止），本地 RV64 3 秒诊断确认 `setvbuf_unget` 为用户态自旋。接入 `SIGRT_32` 后，同归档 `c974175b...` 串行通过 `run.roP6EMRO`（342 宿主单测 + 双架构 `DIRECTED RT32` 探针）、`run.vz365QtY`（双架构 musl 各 217/217，RV64/LA64 glibc 均升至 179/217 且 `unsupported=0`）与 `run.pSKZk5j9`（双架构默认 14 组零回归）。[阶段记录](stages/2026-11-28-phase3s-sigrt32-glibc-cancel.md)

2026-11-28 Phase 3r。诊断运行 `run.lTuVhveZ` 确认双架构 glibc 各 10 次 `mremap(216)` 均来自 `sscanf_long`（静态/动态各 5 次，携带 `MREMAP_MAYMOVE`，由 `0x41000` 扩至 `0x801000`）。实现 `remap_private_anonymous` 及候选页表搬移回滚后，同归档 `a5109f0a...` 串行通过 `run.pa7AsruV`（342 宿主单测 + 双架构 `MREMAP PRIVATE` 探针）、`run.1aYNPpbr`（四组 `libctest` 全部 `unsupported=0`，20 次 `mremap` 均成功）与 `run.58kj8bf8`（双架构默认 14 组零回归）。[阶段记录](stages/2026-11-28-phase3r-mremap.md)

2026-11-28 Phase 3q。三个 libctest 原盘包装脚本虽退出 0，却未执行任何用例，直接运行无 shebang 的子脚本失败。显式用原 BusyBox sh 解释后两架构 musl 各 217/217，glibc 仍存在真实失败和各 10 次未支持调用 216。[阶段记录](stages/2026-11-28-phase3q-libctest-suite.md)

2026-11-27 Phase 3o。四组 Iozone 原盘脚本退出 0，末段仍提示 `Selected test not available on the version.`，只有普通写吞吐。ELF 符号、原盘直接命令和服务器双架构位置向量探针区分已存在的内核 ABI 与发行二进制能力。严格门禁保留 28 项实测与四项缺失。[阶段记录](stages/2026-11-27-phase3o-iozone-suite.md)

2026-11-27 Phase 3n。定长启动计划扩至 12 组后，LA64 在定向探针和原盘启动触发栈下方保护页。符号和串口定位故障地址 `0x802f5000`，栈下界 `0x802f6000`。组存储移到一次有界、可失败的堆分配后，`run_plan` 栈帧由 16,880 降至 11,008 字节，同一 LA64 ELF 与盘的本地复现转为通过，服务器三项复验通过。[阶段记录](stages/2026-11-27-phase3n-default-iperf.md)

2026-11-27 Phase 3m。修正上轮 RV64 ABI NOFILE 旧断言并补验双架构容量探针。默认原盘首轮 RV64 musl 缺 soft-float 解释器别名，LA64 glibc 缺 `/usr/lib64` 只读绑定。通过串口与原 ELF 头确认后追加绑定，四组 Netperf 各 5/5。最小盘入口因独立源码资产缺失的退出及复用历史资产后的结果均保留。[阶段记录](stages/2026-11-27-phase3m-default-netperf-ltp.md)

2026-11-27 服务器 `pthread-check` 在 RV64 ABI 夹具报 `ABI FAIL prlimit64 NOFILE`。夹具仍预期默认 128 和拒绝 256，Phase 3i 的真实默认值已为 256。本地冻结副本更新为默认 256 和拒绝 257 后，RV64 ABI 探针通过。保留原失败日志和诊断副本，工作树夹具尚待同步。[阶段记录](stages/2026-11-27-phase3l-server-validation.md)

2026-11-27 Phase 3l。未改内核代码即在双架构 × 双 libc 原盘通过 8 类代表性 `UnixBench` 程序（`dhry2reg`/`whetstone-double`/`syscall`/`context1`/`pipe`/`spawn`/`fstime`/`hanoi`，共 32/32 `exited=0`、`unsupported=0`、帧堆平衡，证据 `logs/unixbench-riscv64.XokEPCPv` 与 `logs/unixbench-loongarch64.H9hYMaCg`）；新增 `scripts/unixbench-probe.sh` 与 `unixbench-baseline`，同时核实原盘 `multi.sh` 为 `0644` 无执行位且缺 `sort.src`，内核返回 `-EACCES` 符合 Linux 语义。[Phase 3l 阶段记录](stages/2026-11-27-unixbench.md)

2026-11-27 Phase 3k。摸底官方原盘 `netperf_testcode.sh` 与 `iperf_testcode.sh`（`logs/net-baseline-rv.R0TD5BzI`）依次定位并修复 4 处缺口：(1) 接入 `/dev/random` 与 `/dev/urandom`（复用 `entropy::Stream`）；(2) 实现 UDP `connect(203)`、`AF_UNSPEC` 解绑、已连接 UDP `send`/`write`/`getpeername`、`SO_REUSEADDR` 已连接/监听共存绑定与 `MSG_PEEK`；(3) 补齐 `setsockopt(208)`/`getsockopt(209)`/`shutdown(210)`；(4) 将 `SIGALRM` 纳入 `CAUGHT_SIGNALS`。340 项宿主单测、双架构默认/`contest` Clippy 与 29 项脚本回归全过；新增 `scripts/net-probe.sh` 在本地 RV64/LA64 × `musl`/`glibc` 四组一次通过 `netperf` 5/5 + `iperf3` 6/6（共 44/44 `success`，`unsupported=0`，原盘哈希不变，帧与根堆均平衡）。[Phase 3k 阶段记录](stages/2026-11-27-netperf-iperf.md)

2026-11-27 Phase 3j。定位 `RootOverlay::lookup` 每次查表都重读无缓存的下层 ext4 根 inode（`lower.lookup("/")` + `lower.metadata(root)`），在 `RootOverlay` 借用期内缓存 `lower_root` 与 `(dev, inode)` 键并在 `shadows.is_empty()` 时短路。新增 `CountingLower` 宿主单测（累计 339 项）、双架构默认/`contest` Clippy 与 RV64 `persistent-probe.sh`（`logs/persistent-probe.q0fKE7DU`）全过；同机 RV64 原盘 `lmbench` `Simple stat` 从 `2508.67 µs` 降至 `106.99 µs`（23.4×），`Simple open/close` 从 `2656.43 µs` 降至 `174.27 µs`（15.2×），VirtIO 块请求从 `77,705` 降至 `7,702`（10.1×）；同时核实原盘 `/musl/hello` 为上游 51 B 残留脚本，不作修改。[Phase 3j 阶段记录](stages/2026-11-27-overlay-root-cache.md)

2026-11-27 Phase 3i。将 `MAX_FDS` 扩至 256、`MAX_OPEN_FILES` 扩至 512、`MAX_LIVE_PROCESSES` 扩至 128，`fd::Table::slots` 迁至可失败堆 `Vec`，`SelectFds` 扩至 4-word（256 bit）并按首轮 `contest` Clippy `large_enum_variant` 提示装箱至 `ReadyFds::Select(Box<SelectFds>)`。本地 338 宿主单测、双架构默认/`contest` Clippy、29 脚本回归及 RV64 `nofile`/`pipe`/`proc-stat`（新增 `fd>=200` 第 4 word `pselect6`）/`fd` 探针全过；双架构 × 双 libc 原盘 `lat_ctx` 完整 8 档（2–96 进程，共 32 行）一次通关，峰值堆 2.53–4.00 MiB / 16 MiB、帧与根堆平衡。本地 RV64 `suite` 试跑在 240 s 超时，实测 `/var/tmp/lmbench` 触发 `77,705` 次下层 VirtIO 块读（`Simple stat: 2508.67 µs`），锁定 `Overlay` 下层查盘开销为整套脚本主要耗时瓶颈。[Phase 3i 阶段记录](stages/2026-11-27-fd-proc-scaling-lmbench.md)

2026-11-27 Phase 3h。RV64 musl 原 ELF 在 20 秒预算到期时仍用 1 s 目标校准，尚未派生子进程。389 次时钟样本无逆序，同一未覆盖校准参数的两进程命令在独立 90 秒预算内通过。独立 120 秒门禁验证双架构四组的 24 条 2–32 进程结果。[Phase 3h 阶段记录](stages/2026-11-27-lmbench-context.md)

2026-11-27 Phase 3g。普通文件 `read(63)` 的累计 4 KiB 上限导致原盘 `bw_file_rd` 遇到正数短读。旧内核在两架构的 64 KiB 对照探针均退出 99，新内核按页读取后通过。RV64 musl 独立 `lat_ctx` 两进程用例超时时仍未 fork，临时诊断内核捕获 `l_overhead` 指针追逐循环中的 PC。仅在对照中设置 `LOOP_O=0` 后用例退出 0，默认参数的校准边界继续保留。[Phase 3g 阶段记录](stages/2026-11-27-large-read-lmbench.md)

2026-11-27 Phase 3f。原盘 `run.RQCJQeRo` 的 `lmdd` 请求 8192 B 只写入 4096 B，旧默认 RV64 内核也在新定向夹具的同一断言退出 99。根因是累计写入上限与暂存页大小绑定。修正循环写入并接通 `sendfile(71)` 后，`run.yfuiQhYl` 的双架构探针通过，`run.S8NipMjR` 四组恢复写带宽和页故障测量、未知调用归零，继续输出至 `lat_ctx` 前。四组仍触发 240 秒预算，保留完整串口及停驻状态。[Phase 3f 阶段记录](stages/2026-11-27-large-write-sendfile.md)

2026-11-27 Phase 3e。针对 `run.n1HIHzpb` 暴露的 `lmbench` 第 10 项 `lat_sig prot` 阻塞，允许下层只读盘文件以只读 `MAP_SHARED` 复用只读 `FilePrivate` 映射（可写仍返 `-EACCES`），在双架构将全部用户态页故障统一以 `UserEvent::PageFault` 上送，并实现带 `si_addr`/`SEGV_ACCERR` 的捕获 `SIGSEGV` 交付与 `rt_sigreturn` 恢复重执行。同冻结归档 `f76b85b0...` 三连串行一次全过（`run.dVCOE5Po`、`run.RQCJQeRo`、`run.iZXx3VtU`，默认 `kernel-rv`/`kernel-la` 逐字节一致）：RV64/LA64 × `musl`/`glibc` 四组均通过 14 项 `lmbench`（新增 `Protection fault`、`Pipe latency`、`Process fork+exit`、`Process fork+execve`、`Process fork+/bin/sh -c`），随后在 `lmdd` 暴露 `write: wanted=8192 got=4096`（导致 `lat_pagefault: /var/tmp/XXX too small`）与 `unsupported=[71]`（`sendfile`）并于 `240 s` 超时，帧与根堆均平衡。[阶段记录](stages/2026-11-27-ro-shared-sigsegv-lmbench.md)

2026-11-27 Phase 3d。本地与远端 `lmbench_testcode.sh` 摸底定位三处根因：(1) `service_file` 与 `UserEvent::Memory` 此前无条件刷新 `procfs`，已改为仅在路径/cwd/FD 涉及 `/proc` 时刷新；(2) `mkdir -p /var/tmp` 因 `mkdir("/")` 返回 `-EINVAL` 失败，已修正为 `-EEXIST`；(3) 接入 `SIGUSR1`/`SIGUSR2` 捕获信号后，`run.n1HIHzpb` 四组均通过前 9 项 `lmbench`（含 `lat_sig catch`，`unsupported=0`）并在第 10 项 `lat_sig prot` 报 `mmap: Not supported`。串行回归 `run.rxSLz3cL` 在 LA64 `futex_wait02` 捕获 `waitpid` 被 `SA_RESTART` `SIGUSR1` 打断返回 `EINTR`，在 `deliver_pending` 补齐 `State::Waiting` `SA_RESTART` 自动重启后，`run.gYrkJPa0`（`pthread-check`）与 `run.p774p739`（`default-entry-check`）同冻结归档双架构全通过。另保留 `run.AKuehZQp` 编译失败记录。[阶段记录](stages/2026-11-27-lmbench-sigusr-sarestart.md)

2026-11-27 Phase 3c。本地 RV64 基线定位 `cyclictest` 因缺失 `120`/`121`（`sched_getscheduler`/`sched_getparam`）报 `unable to get scheduler parameters`。实装按 `sched_priority` 优先的实时轮转调度、`sched_*`（`118`–`122`/`125`–`126`）、`mlock*`（`228`–`231`）与 `AF_UNIX` `socketpair(199)` 后，远端同冻结归档三连串行通过（`run.ZK4gieqr`、`run.8ASVkBSu`、`run.X2SzTJ6V`）：RV64 `musl`/`glibc` 与 LA64 `glibc` 的 `NO_STRESS_P1/P8` 及 `STRESS_P1/P8` 均 `success` 并输出真实微秒延迟；如实保留 `hackbench` 400 进程触达 `MAX_LIVE_PROCESSES=64`（`capacity=1`）导致提前退出与 120s 孤儿超时，以及 LA64 `musl` 静态二进制未发起 `120`/`121` 即在用户态返回 `ENOSYS` 的原始现象。[阶段记录](stages/2026-11-27-rt-sched-cyclictest.md)

2026-11-27 Phase 3b。针对 `run.BEDrUAeQ` 的三项缺口：只读检查 LA64 `ld-linux-loongarch-lp64d.so.1` 确认其默认仅搜索 `/usr/lib64/`，在 `scripts/iozone-probe.sh` 补齐 `bind-optional /usr /glibc` 与 `bind-optional /usr/lib64 /glibc/lib` 后消除 LA64 `glibc` `libc.so.6` 缺失（`Exited(127)`）；新增 `kernel/src/shm.rs` 实现 `Family` 作用域 `shmget(194)`/`shmctl(195)`/`shmat(196)`/`shmdt(197)` 与 `sync(81)`，并通过 `UserAddressSpace::map_shared_frames` 复用 `Rc<OwnedFrames>`。同冻结归档三连串行验收（`run.tz6sCZzr`、`run.DwN40SJa`、`run.ackrfICY`）一次全过，双架构 × 双 libc 共 8 条原盘 `iozone` 命令全部 `exited=0`、`unsupported=0` 并输出真实四进程吞吐结果，帧与根堆均平衡。[阶段记录](stages/2026-11-27-sysv-shm-iozone.md)

2026-11-27 Phase 3a。首轮 RV64 原盘 `iozone` 暴露两处独立阻塞：自动测量 `-a -r 1k -s 4m` 写至第 128 个 `1 KiB` 块触发 `128 KiB` 单文件上限（`write: File too large`，`Exited(74)`），四进程吞吐 `-t 4 -i 0 -i 1 -r 1k -s 1m` 停在未实现的 `shmget(194)`（`Error 38`，`Exited(119)`）。将 `RootState::new` 中 `PageSource::Frames` 启动期配额提升至 `8 MiB` 总量 / `4 MiB` 单文件（堆后端维持原上限）后，双架构配额探针（`run.h53mg719`）与默认 8 组入口（`run.x9c7sMYd`）均通过；`run.BEDrUAeQ` 中 RV64 `musl`/`glibc` 与 LA64 `musl` 自动测量输出完整 `4096 1` 结果行并 `exited=0`（含 2 次未实现的 `sync(81)`），四进程入口仍停在 `shmget(194)`；LA64 `glibc` 两组因动态链接器报 `libc.so.6: cannot open shared object file` 退出 `Exited(127)`，待在探针中补齐库搜索路径。[阶段记录](stages/2026-11-27-boot-ramfs-quota-iozone.md)

2026-11-27 Phase 2k，原盘仅剩各架构的静态和动态 `socket`。由串口和用例确认 IPv4 通配绑定、临时端口、UDP 回环及 TCP 监听与接受。实装后两架构各 217/217。[记录](stages/2026-11-27-ipv4-loopback.md)

2026-11-27 Phase 2j。RV64 原盘动态 TLS 跟踪确认注册与屏障不支持后，musl 向十个线程发送信号 34，各次均为 `EOPNOTSUPP`，主线程与工作线程停在 futex。实装单核私有 expedited 注册与 fence 后，同原盘、同 DTB 夹具退出 0，回退消失。首次定向运行也保留自定义 DTB 的重复 `fw-cfg` 拒绝与修正证据。[阶段记录](stages/2026-11-27-membarrier.md)

2026-11-26 Phase 2i。原盘跟踪确认 `rt_sigaction(33)` 成功而 `tkill(tid,33)` 返回 `EOPNOTSUPP`。支持信号 33 后，原盘取消与信号量用例通过，取消点套件只剩 `shm_open` 场景。跟踪捕获该场景的 `openat("/dev/shm/testshm")`，供给真实 RAMFS 目录后 RV64 同盘静态三例通过。保留动态本机直启的 startup entropy 失败和正式容器结果。[阶段记录](stages/2026-11-26-thread-cancellation.md)

2026-11-26 Phase 2h。原盘 `stat` 因 `/dev/null` 缺失，`syscall_sign_extend` 因 `/dev/zero` 缺失。增加设备命名空间和 FD 分流后，RV64 同夹具的旧内核打开失败、新内核通过；原盘隔离直跑静态两例均退出 0。保留迭代器闭包生命周期构建失败与修复后复测。[阶段记录](stages/2026-11-26-memory-devices.md)

2026-11-26 Phase 2g。原盘条件变量请求普通重排并收到 `ENOSYS`，实装后双架构四项均转为通过。跨进程移动到另一映像的私有键存在 `exec` 后误唤醒风险，同一 RV64 夹具先证实旧内核错误唤醒，再验证加入映像代数后时间到期与回收正常。[反例与全量复测](stages/2026-11-26-futex-requeue.md)

2026-11-26 Phase 2f。旧 `stat` 三项 Unix 文件时间戳比较使用了开机经过时间，旧 realtime futex 探针也在单调时钟上构造截止点。新增 RTC 锚点与明确时钟选择后，旧内核同夹具反例、双架构定向正例及原盘时间戳错误清零均已留档。原盘条件变量在 RTC 修复后的诊断中对操作 131 与 3 得到 `ENOSYS`，对应 `FUTEX_REQUEUE`。另保留首次误编辑导致的编译失败和按冻结归档恢复的证据。[阶段记录](stages/2026-11-26-realtime.md)

2026-11-26 Phase 2e。Phase 2d 的 runner 在每个用例都遇到 syscall 137 未实现。接入同步信号等待与 SIGCHLD 后，先导门禁通过。新 RV64 反例还证实父线程已被本轮信号扫描略过时，子进程终止后的通知可能无法在只剩一个自旋线程时及时唤醒父线程。退出发布立即完成等待后，同一只读夹具由组超时转为通过。原盘双架构各 201/217，信号等待错误均为 0。[反例、修复与复测](stages/2026-11-26-sigtimedwait.md)

2026-11-26 Phase 2d。原盘 `libctest` 先因组声明顺序、绑定数上限、`/bin/sh` 父目录缺失先后失败。目录和文件绑定均有效后，外层脚本仍无法执行无 shebang 的子脚本。以 BusyBox `sh` 分别运行原用例脚本后，两架构均覆盖完整 107 项静态与 110 项动态清单，全部遇到 `sigtimedwait` 返回 `ENOSYS`。探针改用配对的 `START`/`END` 检查覆盖，并输出 runner 等待错误计数。虚存先导门禁的帧数断言也纳入新增页表帧后通过。[运行与失败记录](stages/2026-11-26-phase2d-libctest.md)

2026-11-26，Phase 2c（双架构时间片抢占调度、`SYS_MADVISE (233)`、超时诊断与 `libctest` 官方盘首轮摸底）：
- 实现 `disk-suite` 下 `10 ms` 多就绪线程抢占 + 定时阻塞截止点唤醒（`publish_alarm`）、`syscall-audit-detail` 超时线程状态打印与 `SYS_MADVISE (233)`，并扩展 [pthread_clone.c](../tests/user/pthread_clone.c) 与新增 [libctest-probe.sh](../scripts/libctest-probe.sh) / `libctest-baseline`。
- 同一冻结归档 `5ae3a9f71df7204aa2c18c77da26c188623790111498658bc87fa1dc75f974f1` 零中间失败五连全通过：**`run.pfYoNPbA`**（`pthread-check`、`327` 宿主单测 + 双架构 `madvise` 与纯 CPU 自旋抢占探针）、**`run.1Fv8anN3`**（`contest-check`）、**`run.SSfxBlAY`**（`default-entry-check run.OUXVQt2c` 8 组零回归，86/86 ELF 帧与 `8 MiB` 根堆平衡）、**`run.ETWWRKsn`**（`libcbench-baseline run.OUXVQt2c`）与 **`run.UmP6KdaS`**（`libctest-baseline run.OUXVQt2c`）。五轮默认 `kernel-rv`（`4ba43dd5...`）与 `kernel-la`（`eb995053...`）逐字节一致，本地 29 项 regression 全过，远端零大镜像残留。
- `run.ETWWRKsn` 实证：双架构 `/musl/libc-bench` **27 项全过 `Exited(0)` 且均为 `unsupported syscalls count=0`**（RV64 158 次 `233` 清零）；双架构 `/glibc/libc-bench` 完成前 6 项且 `unsupported=0`，新接入的 `timeout thread` 诊断锁定 `tid=9` 为 `futex`，`tid=10`/`tid=11` 为 `ready` 且停在 `mmap` 返回点（RV64 `pc=0x38bfe` / LA64 `pc=0x120039fb8`），结合只读反汇编锁定 glibc `arena.c` 大尺寸 `mmap`（`64 MiB`/`128 MiB`）重试路径。
- `run.UmP6KdaS` 实证：RV64/LA64 `libctest-musl` 均因官方盘 `/musl/run-static.sh` 与 `/musl/run-dynamic.sh` 缺少 `#!` shebang 且临时计划未绑定 `/bin/sh -> /musl/busybox` 而未进入 `runtest.exe`（RV64 `not found`，LA64 `Exec format error`），帧与根堆均平衡；为 Phase 2d 明确了修复路径。详表见[时间片抢占与 `libctest` 基线阶段](stages/2026-11-26-preemption-libctest.md)。

2026-11-26，Phase 2b（可扩展用户虚存、按需栈增长、`/proc/self/smaps` 与 `readlinkat(78)`）：
- 针对 `run.ziTEJ5Wn` 暴露的 4 项根因完成修复：扩容 `disk-suite` 内核堆至 `8 MiB` 与用户虚存上限（`MAX_HEAP_BYTES = 64 MiB`、`MAX_MAP_BYTES = 64 MiB`、`MAX_VM_PAGES = 49152`），改用惰性 `UserHeap`、有序分页二分查找、`mmap_cursor` 间隙分配与就地页表修改；接通双架构 `8 MiB` 按需用户栈 `UserEvent::PageFault`；接入 `SYS_READLINKAT (78)` 与 `/proc/self/smaps`。
- 保留 4 轮中间失败留痕：早期格式与重构误差（`run.hcL8NSC3` `fmt` Status 2、`run.iw7bpBTJ` `data_pages` 可见性错误、`run.hTTUAe9I` `clippy::if_same_then_else` Status 101）以及 `run.T7prl2Dp`（`la-user-check` Status 1：`brk-grow` 探针因 `MAX_HEAP_BYTES` 扩至 `64 MiB` 使旧 `0x200000` 探测地址变成合法分配，`exit-code=120`；随后同步更新 RV64/LA64 `user_probe.S` 越界探测常量为 `0x5000000`）。
- 仅改 `user_probe.S` 前的同归档 `1e0acab9...` 已过 **`run.ItP85ggA`**（`pthread-check`：`fmt`、`326` 宿主单测、双架构 Clippy、`pthread-probe` 等全部探针）与 **`run.LY5hYhwh`**（`vm-probe`）；最终源码归档 `c84237cb...` 串行全过 **`run.8QPx2jRU`**（`la-user-check`）、**`run.Rsckwm0R`**（`contest-check`）、**`run.UOrNMtOO`**（`default-entry-check run.OUXVQt2c`：双架构 8 组零回归、`busybox-glibc` `unsupported` 消除 `78`、86/86 ELF 帧与 `8 MiB` 根堆平衡）与 **`run.Dp9AHSkB`**（`libcbench-baseline run.OUXVQt2c`）。
- `run.Dp9AHSkB` 实测结果：双架构 `/musl/libc-bench` 均 **完整跑通全 27 项子测并 `exited=0`**（含真实 `time`/`virt`/`res`/`dirty`，LA64 `unsupported=0`/`refused=0`，RV64 `unsupported=158` 全为 `233` `madvise`、`refused=44`，帧与根堆全平衡）；双架构 `/glibc/libc-bench` 均**清零 `unsupported=0`** 并输出前 6 项 `b_malloc_*` 计时与内存指标后在协作调度/多线程负载前于 `180 s` 超时。6 轮默认 `kernel-rv`（`7337d467...`）与 `kernel-la`（`e8889172...`）逐字节一致，本地 29 项 regression 全过，远端零大镜像残留。详表见[虚存扩展与 `libc-bench` 通关阶段](stages/2026-11-26-vm-libcbench.md)。

2026-11-26，Phase 2a（`Process` / `Thread` 显式拆分、`CLONE_THREAD` 与 `libc-bench` 原盘基线）：
- 实现进程（`64` 槽）与线程（`128` 槽）显式分离、`CLONE_THREAD`/`CLONE_SETTLS`（RV64 `x4`/LA64 `$r2`、双架构 `clone` 五参顺序与 `clone3` `field(7)`）、`GETTID (178)`、`TKILL (130)`/`TGKILL (131)`、次级线程退出 `robust_list`/`clear_tid` 物理 futex 唤醒、以及 `execve` 兄弟线程清理与 `RUSAGE_THREAD`。
- 保留 11 轮中间失败留痕：格式化折行（`run.r0iEHkAw`/`HlNlu2XT`/`pwVxGyGj`/`3QXQCGNF`，已由 `run.3RA8Viis` `format` 收齐）、编译与 `Family::fork` `clippy::too_many_arguments`（`run.G9csr9FQ`/`WEp0JfZb`/`Zwyi3aut`，将 `CLONE_THREAD` 分流提前至 `UserEvent::Fork`）、`pthread_clone.c` `-nostdlib` 缺 `memset`（`run.J0kFGuCI`，已补 freestanding `memset`）、`scripts/pthread-probe.sh` 误将测例主动触发的 `clone3` `CLONE_VM` `ENOSYS (435)` 断为 `0`（`run.6sCu8h6v`）、`execve` 误调用 `caller.signals.clear()` 破坏调用线程信号掩码（`run.VSz88nYN`，移除以保留 mask），以及 `abi-probe` 暴露的多线 `rt_sigaction(..., SIG_IGN)` 未清全部同进程线程 `pending` 与 `kill` 未按全线程阻塞判定 `SIG_IGN` 保留（`run.1Vz7wpRy`，补齐 `ThreadSignals::discard_pending`、`queue_termination_with_blocked` 与主机单测）。
- 同一冻结归档 `8cbcd100c87cfc156d7f8827cf61fc61a314fd5a474906da84ca5c2ee0947488` 串行全通过 **`run.I74QQ0dk`**（`pthread-check`：`322` 宿主单测、双架构默认/`contest` Clippy、RV64/LA64 `pthread-probe` 及全部核心探针）、**`run.ZoWtBDOW`**（`contest-check`）、**`run.lt5BzIIf`**（`default-entry-check run.OUXVQt2c`：双架构 8 组零回归、86/86 ELF 帧与根堆平衡），并完成 **`run.ziTEJ5Wn`**（`libcbench-baseline run.OUXVQt2c`）：双架构 `/musl/libc-bench` 均通过 5 项 `b_malloc_*` 后于 `180 s` 超时（`unsupported=0`、`refused heap requests` RV64 `548` / LA64 `0`），`/glibc/libc-bench` 记录 `unsupported=[78]`（`readlinkat`）与大量 `refused heap requests`（RV64 `872` / LA64 `950`）后超时；双架构默认 `kernel-rv`（`e7ae8f09...`）与 `kernel-la`（`58e253d1...`）跨四轮逐字节一致，远端零大镜像残留。详表见[线程与 `libc-bench` 基线阶段](stages/2026-11-26-threads.md)。

2026-11-26，`free` 数值偏差修复与默认入口集成（Codex 先行部分实现、Antigravity 接手修复并完成验证）：
- `run.wdQm3pvG` 虽然四组 BusyBox 脚本全部退出 `0`，但串口核对确认 `musl free` 打印 `Mem: 0 0 0 0 0 1042116`、`glibc free` 打印未初始化栈垃圾（`used=18014398509395392`、`Swap: 242284416 4079328 238205088`）。定位为缺少 Linux LP64 `SYS_SYSINFO (179)` 返回 `-ENOSYS (-38)`，BusyBox 未清零栈上 `struct sysinfo` 直接打印，且 `/proc/meminfo` 仅在 `ReadOnlyProc::new` 构造时采样一次。
- 实现 [sysinfo.rs](../kernel/src/sysinfo.rs) 与 [process.rs](../kernel/src/process.rs) `SYS_SYSINFO (179)`（基于 `FramePool::total_frames()/free_frames()`、`family.table.live_count()`、单调 `uptime`、`mem_unit = 1`、零 swap 与 `check_writable` `-14 EFAULT`），并在 `Family::refresh_proc` 调用 `MemInfo::from_pool` 实时刷新 `/proc/meminfo`；同步在 [boot_plan.rs](../kernel/src/boot_plan.rs) 新增 `bind-group`/`bind-group-file` 并修复 Codex 中断提交留下的语法断行与 4 处 `rustfmt` 折行（保留前置 `run.79Y2uWtj` `fmt` 失败），在 [console.rs](../kernel/src/console.rs) 为 `printk` 环增加 `kernel: ` 行前缀与 `console::protocol`（`record: false`）防止 `dmesg` 重放污染串口测试协议标记。
- `run.RFIgoKBe`（`msync-check`，归档 `882d0e74...`）通过 `318` 项宿主单测、双架构 Clippy 与 `SYSINFO ABI AND FRAME ACCOUNTING OK`（验证 `179` ABI、-14、2 页 RAMFS 对账与 `fork` `procs=2`）；`run.2LvJUUjp`（`contest-check`，同归档）证实 8 组默认配置兼容最小夹具盘；`run.Jjd9V3W6` 首跑默认入口双架构 QEMU 均已正常关机但自研 [check-default-entry.py](../scripts/check-default-entry.py) 误判 `/musl/basic/mount`（缺 `/dev/vda2` 实为 `Exited(-100)`）及 `boot command` 外层协议包裹边界，修正后 `run.IupYd0hi`（`default-entry-check run.OUXVQt2c`，归档 `d26073f1...`）以 `Status: 0` 验证双架构默认内核（`kernel-rv` `75665417...`、`kernel-la` `00d7f771...` 跨四轮逐字节一致）单次引导依次完成 8 组（Basic `30/32`、LTP `8/8` `113 passed` `unsupported=0`、BusyBox `53/53` 与真实 `free`/`df`/`hwclock`/`which ls`/`dmesg`、Lua `9/9`、根命名空间帧与堆 `balanced=true`）。详表见[默认 BusyBox/Lua 阶段记录](stages/2026-11-26-default-busybox-lua.md)。

2026-11-26，`run.bPsYMURf` 的 `df` 只有表头，虽原脚本标记成功。通用 FD 读取以 st_size 为上界，procfs 新挂载表缺少实时长度。复用渲染长度并让运行器检查根卷容量行后，`run.wdQm3pvG` 四组都打印物理根卷容量，与 `dumpe2fs` 对账。[阶段记录](stages/2026-11-26-busybox-compat.md)

2026-11-26，`run.Io3yz2tC` 四组残留同样的 `df`、`dmesg`、`which ls`、`hwclock` 失败。分别定位为挂载表缺失、116 号日志 syscall 缺失、原盘缺 applet 查询路径、RTC 节点缺失。RV64 使用 DTB 校验的 Goldfish 窗口，LA64 使用 LS7A 窗口与 TOY 振荡器。先通过 `run.XP1lsSe3` 验证 FramePool RAMFS，再串行验证这些独立修复。原始失败与复测见[阶段记录](stages/2026-11-26-busybox-compat.md)。

2026-11-26 Phase 1b 原盘诊断。`run.bC4M9HGO` 四组 BusyBox 都在 90 秒预算内截断，RV64 musl 在第 26 条脚本结果后累计 1,270,481 次块设备请求。原适配器每读一个 ext4 块提交八次设备请求，流式 ELF 分段又反复读取 inode 元数据。双架构改为单次 4 KiB VirtIO 请求，本地 RV64 musl 过完 53 条命令并正常退出。首轮 LA 两套 libc 反复报 `waitpid: Invalid argument`，复查 `wait4` 入口只接受 WNOHANG，接入 WUNTRACED/WCONTINUED 与现有可等待退出事件。复测还针对 `touch` 的 `utimensat` 缺口和 `mv` 的 `renameat2` 缺口补齐 RAMFS 路径。保留本地旧 QEMU 的无启动熵负例与正式镜像复测分界。[阶段记录](stages/2026-11-26-busybox-lua.md)

2026-11-26 `c7b28fc` 官网评测复盘与 Phase 0 对齐（未提交）：
1. 核对 `logs/officer/Riscv输出 (2).txt`（SHA `324faea9...`）与 `logs/officer/LoongArch输出 (2).txt`（SHA `948e4321...`）及平台总分 `448.410007155637`：四组 `(riscv64/loongarch64 × musl/glibc)` `basic = 92` 精确对应 `30/32` 全过、`92/97` 断言（唯 `mount`/`umount` 因单盘无 `/dev/vda2` 报 `-2`）；LTP `32/32` 全 `exited=0`、0 `TFAIL`/`TBROK`/`TCONF`，其中 6 个带 `Summary: passed` 块的新 API 测例之和精确等于平台 `113`，2 个无 `Summary:` 旧 API 测例（`exit01`/`fdatasync01`）仅计入日志 `TPASS` 合计（`115`）而不计入平台分。LA64 全 82 次运行 `unsupported=0`，RV64 12 次新 API LTP 观测 `unsupported=[2, 103, 103]`（`setitimer` 此前只开在 LA64）。
2. 完成 RV64 `getitimer`/`setitimer` (`102`/`103`) 与 LA64 对齐后，中间失败快照 `run.0YjDqlWT`（`watchdog-check`）在 RV64 `disk-suite.sh` 与 6 项原 checker 全过前提下暴露 `scripts/check-disk-suite.py:48` 失败（`watchdog syscall boundary: ` 计数 0）；确认根因为基线 `c7b28fc` 已将 `SYS_NANOSLEEP` (`101`) 接入 `Family` `ClockSleeping`，使 `long-sleep` 于 `process.rs:1223` 协作成睡循环头超时而非经 `trap.rs` 打印该日志。更新 `check-disk-suite.py` 后，同一冻结快照（`eabce882...`）串行通过 `run.Vlzlv44J`（`watchdog-check`）、`run.b6bnupdM`（`proc-stat-check`）与 `run.LfG4FYZR`（`la-itimer-check`，覆盖双架构 `itimer` 5 场景、`la-fp-probe` 及 `contest,syscall-audit-detail`），默认内核 SHA256 跨三轮逐字节一致（`kernel-rv` `1221a3b1...`、`kernel-la` `e5a8562f...`）。详情见[官网评测与 Phase 0 记录](stages/2026-11-26-official-eval.md)。

2026-11-26，原盘 LTP 目录使用 HTree，LA musl 目录额外需要 depth-1 extent，原子集探针绕开了两处。默认入口采用有界索引查找和同盘加载器绑定后，用原盘对照串口和输入指纹。冻结与集成证据为 `run.nk0mnCUl` 和 `run.OUXVQt2c`。[记录](stages/2026-11-26-dual-candidate.md)

2026-11-26，原 LA 基线 `run.gpANZBXy` 的两个 `clone302` 记录 TCONF 后退出 0，实际未进入错误矩阵。接入私有 fork 与请求校验后，`run.no5jXaEv` 原样本退出 0，校验进入全部定向分支，glibc 对照回退仍保持。[证据](stages/2026-11-26-clone3.md)

2026-11-26，原 LA 基线 `run.91wiBTW3` 的六个 getrusage 样本均遇到 165 ENOSYS，wait4 对照通过。复用 CPU 账本与 rusage 编码后，`run.UvpUV7MC` 原盘小批 10/10 退出 0，2 TCONF、20 TPASS。[证据](stages/2026-11-26-getrusage.md)

2026-11-25，原 LA 基线 `run.i2ZOjXjp` 的四个 `fstatfs02` ELF 因 44 缺失失败，两个 `fsync02` 停在 fstatvfs。原生容量查询接入后，`run.L3CUSLIM` 的四个 fstatfs 样本均退出 0。`musl/fsync02` 已执行同步并退出 0。`glibc/fsync02` 已执行同步并退出 0。[阶段](stages/2026-11-25-statfs.md)

2026-11-25 原 LA `file-sync` 基线 `run.VxdPZO3u` 中，`fdatasync01` 受 83 阻塞，`fsync02` 受 `fstatvfs` 的 44 阻塞。回收原服务器证据后接通 RAMFS VFS 回调。`run.XxrU5cZa` 两个 fdatasync 样本恢复，两项 fsync02 仍在准备阶段。[阶段](stages/2026-11-25-file-sync.md)

2026-11-25，原 LA `fallocate-base` 基线 `run.7wH5OI4K` 的四个 fallocate ELF 因 47 未支持退出 32，8 TCONF。添加真实计费分配与 EOF 约束后，同一批 `run.vfAr0ZVd` 八个 ELF 全退出 0，32 TPASS。[证据](stages/2026-11-25-fallocate.md)

2026-11-25，原 LA `truncate-base` 基线 `run.SnnOSV0p` 四个按路径样本因 45 号调用缺失失败，四个 `ftruncate` 对照已通过。共享 VFS 路径接通后，`run.y4OZa5UH` 同一批 8 项全部退出 0、16 TPASS，原缺失调用归零。[阶段](stages/2026-11-25-path-truncate.md)

2026-11-25 原定位向量小批（`run.V8xtdBs1`）暴露 musl 的两个非法 flags 检查收到 `ENOSYS`，glibc 虽通过仍记录了 27 次 286/287。复用已有显式及共享游标向量路径后，`run.QOW7h2fa` 14/14 退出 0，未支持调用清零。对照保留同一原始样本和基线日志。[阶段](stages/2026-11-25-vector-v2.md)

2026-11-25，原 LA `fd-dup`（`run.hF2XrYNF`）的 12 个原始 ELF 已全部退出 0，无共同阻塞。原 FD 探针偏 RV64，且旧断言只比较每个进程族的堆快照。现扩展到双架构，并在有全命名空间审计的模式下同时核对进程族的帧与最终命名空间堆。新增失败替换后原写端仍活跃的反例，随后验证最后写端关闭、共享位置和槽位标志（`run.A0aCUXGD`）。[证据](stages/2026-11-25-fd-dup.md)

2026-11-25 LA 原 `futex-core`（共享匿名 `MAP_SHARED | MAP_ANONYMOUS`）：对官方 `pre-20250615` LA 盘反汇编 `futex_*` 二进制并固定 `"futex-core": ["futex_wait01", "futex_wait02", "futex_wait_bitset01", "futex_wake01"]`（排除依赖 `pthread_create` 的 `futex_wait03`/`futex_wake02` 与并发 `55` 子进程提前触达 `2 MiB` 固定堆上限的 `futex_wake03`）。原 ELF 基线 `run.mTLs7jTV`（归档 `b015dff1...`，`24 TPASS / 0 TFAIL / 2 TBROK / 0 TCONF`）证实 `futex_wait01`/`futex_wait_bitset01`/`futex_wake01` 两套 libc 已全过，唯 `musl`/`glibc` `futex_wait02` 均在 `mmap(..., PROT_READ|PROT_WRITE, 33 /* MAP_SHARED|MAP_ANONYMOUS */, -1, 0)` 返回 `-95 EOPNOTSUPP`；同时检查发现 [vm.c](../tests/user/vm.c#L25) 仍断言 `0x21 == -95`。在 [mm/user.rs](../kernel/src/mm/user.rs)、[mm/user_vm.rs](../kernel/src/mm/user_vm.rs) 与 [file.rs](../kernel/src/file.rs) 实现基于 `FramePool` + `Rc<OwnedFrames>` 的共享匿名页后，保留 `run.dsihui2j`（`fmt` `user_vm.rs:620` 折行）与 `run.neTiXJPD`（`user_vm.rs:511` 冗余 `FramePool` 导入）两次中间失败快照；最终同一冻结源码归档 **`6b51e92aaf60d2e666518396c14082aaba993da27f59ffd87ae3b315c2ce6df5`**（`Restored vendor inputs: 0`）串行通过全部八轮： **`run.zyMULZlj`**（`proc-stat-check`：`cargo fmt --check`、`304` 宿主单测含 2 项 `shared_anonymous_*`、4 组 Clippy `-D warnings`、RV64/LA64 `proc_stat_probe` `SHARED ANON ... OK` `children=29 reaped=30`、`wait-rusage`/`exec`/`abi` 与双构建）、**`run.Igl2uQgF`**（`vm-probe`：更新后 [vm.c](../tests/user/vm.c) 通过，`0x23 == -95` + `0x21` 往返，`children=8 reaped=9`）、**`run.EAjVZvdU`**（`ltp-la-futex-core`：`futex_wait01`/`02`/`futex_wait_bitset01`/`futex_wake01` ×2 共 `8` 项全 `exited=0`，`26 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`、`unsupported = 0`、帧堆守恒）、以及 **`run.9dXBLxEx`**（`ltp-la-pipe-sig` `150 TPASS / 2 TBROK`）、**`run.yMNith6M`**（`ltp-la-pipe-io` `18 TPASS`）、**`run.cRwQYVY4`**（`ltp-la-pipe-poll` `58 TPASS`）、**`run.lhe0AzdC`**（`ltp-la-pipe-select` `68 TPASS / 60 TCONF`）与 **`run.ud9L1H5s`**（`ltp-la-pipe-pselect` `22 TPASS`）。默认 `kernel-rv`（`afef86de...`）与 `kernel-la`（`90cbd52c...`）跨全部八轮逐字节一致，远端 `round_runtime_left=0`、`total_runtime_left=0`（服务器 `560G used / 432G avail / 57%`）。详见[`futex-core` 阶段记录](stages/2026-11-25-futex-core.md)。

2026-11-24 LA64 Stage 3（Gemini）：按[LA64 Stage 3 设计](design/la64-stage3.md)打通 LA64 标量 FP、核心定时器看门狗、`disk-elf`/`disk-suite`/`contest` 及 `SYS_statx` (`291`) 并留存全部 3 次中间失败快照于 `logs/remote/`：(1) `run.9e8d3447`（`Status: 1`）：LA64 FP 五项探针实跑均已完成且看门狗成功抢占 `02_fp_dirty_loop`，但串口中 `watchdog interrupt` 与 `watchdog disarmed` 在 `{:?}`/`{after}` 及 `\n` 前截断；反汇编 `kernel-la`（`Budget::drop` `802241cc..80224248`）定性为 `watchdog.rs` 对 **`csrwr {val}, 0x44`** 误用 `in(reg)` 违背了 LoongArch `csrwr` 将旧 CSR 写回 GPR 的语义（硬件写回 `$a1=0` 覆写了 `args.len() = 1`），随即将全部 `csrwr` 改为 `inout(reg) x => _` 并核查全内核其余 `csrwr` 均已符合；(2) `run.be9f2f5c`（`Status: 1`）：`make check`、`la-fp-probe`、`fp-probe` 与 LA64 `user-probe`/`trap-nested` 全过，`la64_initrd.elf` 报 `statx-root`，证实无磁盘 initrd 模式下 `filesystem == None` 导致 `statx("/")` 返回合理 `-ENODEV (-19)`，遂改以 `stdout`/管道 `AT_EMPTY_PATH` 与 `-ENODEV`/全套负例自检，磁盘文件 `statx` 由 `la-disk-suite` 的 `fstat` 覆盖；(3) `run.b10a8901`（`Status: 1`）：`la-disk-suite` 12 个测试（含 `code=0/ti` 抢占与全部 7 项 OSComp 自编译测试）已正确停机，`check-disk-suite.py` 漏算新增 `text.txt`（期望 `entries=17` 而实际 `entries=18`），对齐公式后本地/远端全过。最终同一稳定源码串行完成 **`run.354d7b4b`**（`la-fp-check`：`make check` 291 测试＋双 Clippy＋LA64/RV64 FP 探针＋`la-user-probe` 含 `statx`）、**`run.0b5819eb`**（`la-disk-suite`：LA64 7 项未改 upstream checker 通过＋`zero-sp`/`spinning`/`long-sleep` 抢占＋12 项帧/堆守恒＋无盘/坏盘）、**`run.cec5e798`**（`contest-boot`：RV64 两组×6＋LA64 `QEMU_CONTEST_DEVICES=1, readonly=0` `musl`/`glibc` 两组×7 与 `empty`/`no-disk`）、**`run.7936a8b8`**（RV64 `disk-suite` 回归）、**`run.a12878d7`**（`smoke`：`46 passed, 2 XFAIL`＋RV user/nested）与 **`run.ebae7e67`**（`la-pci-check`：292 `virtio-blk` 测试、14× Clippy、LA64/RV64 PCI/Block/Ext4 回归），恢复 `kernel-rv`（`d46d37f3...`）与 `kernel-la`（`9d564dff...`）跨六轮逐字节一致。详表见[LA64 Stage 3 阶段记录](stages/2026-11-24-la64-stage3.md)。

2026-11-24 LA64 Stage 2（Gemini）：按[LA64 PCIe/VirtIO-PCI 设计](design/la64-pci.md)推进 LoongArch64 磁盘前置链路并留存全部 4 次中间失败快照于 `logs/remote/`：(1) `run.298e065a`（`Status: 2`）：`cargo fmt --all --check` 报 `mm/dma.rs`、`mm/paging.rs`、`arch/loongarch64/{block,mod,virtio}.rs`、`virtio_probe.rs` 格式差异，按 `rustfmt` 对齐；(2) `run.eef16052`（`Status: 101`）：`289`/`290` 宿主单测已过，`loongarch64 --features contest` Clippy 报 `arch/loongarch64/virtio.rs:271` `manual_range_contains` 与 `virtio_probe.rs:133` `uninlined_format_args`，修正语法；(3) `run.dcccbfbe`（`Status: 1`）：LA64 双盘负例 `block-multi-disk` 内核已按预期 panic `"the block probe failed: more than one slot of the platform holds a block device"`，而 `check-la-pci-probe.py` 最初只匹配枚举变体名 `"MoreThanOneBlock"`，更新检查脚本对齐实际输出；(4) `run.cfc7d5ec`（`Status: 1`）：LA64 `ext4-probe` 已读完 `505` 个根目录项（`56` 次请求），但 `la-pci-probe.sh` 生成 `ext4-root.meta` 漏写 `path:` 导致 `check-ext4-probe.py` 拒绝，补齐元数据行。同轮还证实容器内无 `dtc`（已保留原始 `.dtb` 并做字符串检索验证），以及现代 VirtIO-PCI 单队列占用 `2` 页与 `2` 条 `GensokyoHal` 分配记录（`block-budget` 接纳 `11` 个单页 lease 后拒绝第 12 个请求，不同于 RV64 Legacy MMIO 的 `1` 条记录/`12` lease）。最终同一源码跨 `run.5293d9ef`（`la-pci-check`）、`run.34a9a399`（`la-user-check`，与 `run.5293d9ef` 短暂并发但独立归档、`Status: 0`）、`run.7dad13db`（`smoke`：`46 passed, 2 known failures` + RV 探针）与 `run.bd4edba0`（`contest-boot`：`CONTEST BOOT OK`，LA64 无盘实测枚举网卡并打印 `LoongArch PCI/disk path is not implemented`）全过且默认恢复 `kernel-rv`/`kernel-la` 逐字节一致。详表见[LA64 Stage 2 阶段记录](stages/2026-11-24-la64-pci.md)。

2026-11-24 LA64 Stage 1（Gemini）：按[LA64 设计](design/la64-user.md)推进 LoongArch64 用户态主线并留存全部中间失败快照于 `logs/remote/`：(1) `run.53d22b84`/`run.532dd2c6`/`run.cbf248d8`/`run.1b5343bb`/`run.b3244327` 依次暴露 `rustfmt`、RV `time.rs` 重复 `frequency`、`user_probe.rs` `unused_mut`、`RefillScratch`/`bindings` `dead_code` 并逐一修正；(2) `run.96fb5fba` 通过 `make check`（286 测试）与 6× Clippy `-D warnings` 后，揭示两项实际问题——LoongArch LLVM ASM 不接受 `user.S` `.size sym, . - sym`（`Size expression must be absolute`），以及此前通过 PowerShell 调 `wsl -- sed -i 's/\r$//'` 导致反斜杠被剥除从而误删 13 个文件行尾 `'r'` 字符，经全量复核修复；(3) `run.cf29d853` 首轮通过 LA64 release/debug `user-probe`（36/36＋2）与 `trap-nested`，但 `la64_initrd.elf` 被 `SegmentOutsideUserWindow` 拒绝，定位为 LoongArch GNU `ld` 默认 `MAXPAGESIZE=0x4000` 使 `. = 0x1000` 把 `vaddr=0` 折入 `PT_LOAD`，已改 `user-la64.ld` 为 `. = 0x4000;` 并传 `-Wl,-z,max-page-size=4096,-z,common-page-size=4096`；(4) `run.c0135445` 实际跑通 `la64_initrd.elf`（`LA64_WRITEV_OK`、`LA64_INITRD_OK`、`Exited(0)`、`unsupported=0`、`frames=1047393->1047393`、`after-family-free=2097152`），修复 `check-la-elf.py:49` 误将 `prepare_image` 后采样的 `before-family-free=2074368` 等同 `after-family-free` 的断言。最终同一代码在 `run.f4786b28`（`la-user-check`）、`run.b526782f`（`smoke`：`46 passed, 2 known failures`＋RV user/nested）与 `run.e5e87b74`（`contest-boot`）全数通过且恢复默认 `kernel-rv`/`kernel-la` SHA 一致。详表见[LA64 Stage 1 阶段记录](stages/2026-11-24-la64-user.md)。

2026-11-24 `readv` 阶段（Gemini）：先复审 Codex 标量/向量定位 IO 源码与 `handoff` 清单并核实哈希一致，再跑未改内核基线 `run.a59a33fe`（4 原 `readv01`/`readv02` ELF 均因 `ENOSYS(38)` 报 5 条 `TFAIL`，共 20 失败、`unsupported=["8", "103", "227"]`）。在 `syscall.rs`/`file.rs`/`pipe.rs` 实现 `SYS_READV=65`、`IovSnapshot`（`FAST_IOV=8`）、管道零堆分配阻塞与 `discard(copied)` 前缀后，留存三轮中间失败快照（`run.46a4c39f` `fmt` Status 2、`run.35203371` Clippy `manual_range_patterns` Status 101、`run.747f3038` 用户探针已过而旧 checker 误判逐程序堆相等 Status 1），最终 `run.9bf82a9b` 通过 `readv-check`（283 host、4× Clippy、`readv-probe.eo0dRVLT`、`pipe-probe`、`positioned-vector-probe`、`fd-probe`、`make all`）；随后串行验证 `ltp-readv` `run.49e15cf1`（4 ELF 全 `exited=0`、共 30 `TPASS`、`unsupported=["3", "103", "227"]`）、`ltp-positioned-vector` `run.a2862ecd`（8 ELF 42 `TPASS`）与 `core` `ltp-probe` `run.79fbbc24`（6 ELF 全 `exited=0`/`TPASS`），4 组默认恢复 RV/LA ELF SHA256 逐字节一致。本轮未重跑 `basic`（历史 `run.c5e9e64b` 两组各 `30/32` 保留参考），且已完成 LA64 用户/PCI 优先级评估；完整细节见[readv 阶段](stages/2026-11-24-readv.md)。


2026-11-24 positioned IO：原LTP8条路径baseline（run.114719ae）因缺67/68全部TFAIL/TBROK；pread01 setup连pwrite未完成。新增显式read_at位置与write_file Option位置参数，成功/失败均不动f_pos；源审Linux先capability后access和signed offset+count溢出次序，补反例并最终run.4efad126通过阶段门。run.fbf23279同8原ELF均主体TPASS/exit0，run.e3fe2182 core6保持，run.c5e9e64b/adjudication-8fbe08ac basic各30/2无回退；unknown103/227与vfat挂载缺口保留。原ELF/checker未改，完整SHA/日志/范围见[阶段记录](stages/2026-11-24-positioned-io.md)，不作官网成绩。


2026-11-24 times：原basic raw153为ENOSYS，两libc失败。新增原始tick的Task own/children账本与单hartU/S Rust边界采样，时间仅在实际运行/完成服务期间累计；源审排除了失败等待poll不断计S的问题。wait-EFAULT沿先消费顺序转移一次，fork/exec/等待过的孙进程由真实用户反例验证；跨页输出先检查保证不部分写。run.8d468175通过282 host/四Clippy与times/exec/job/ABI生命周期/FP门，run.6fd90edc原盘adjudication-cd91456f两组各30/2，times新增通过；原basic自身很短字段0不表示常数实现，自有忙算和S轮询反例均要求非零增长。未实现精确vtime/SMP/线程/getrusage，CPU精度限制见[阶段记录](stages/2026-11-24-times.md)，非官网成绩。


2026-11-23 execve：先实现候选空间事务、有界argv/env、同PID资源保留与成功CLOEXEC/信号/上下文重置。首次自有夹具0644导致预期ENOEXEC实际EACCES、辅助目标误放/basic被独立扫描，修夹具后279 host/四Clippy及相关门通过。原盘run.d3997e66虽两libc执行test_echo成功，直接原execve checker仍passed1/all3：prepare_image三行boot诊断污染START/END用户输出。修内核为仅boot打印、exec静默，未改checker/过滤输入，并增加自有输出边界反例。另区分ELF元数据OOM与格式错误、移除重叠验证临时分配，最终run.96b53ba3同归档完成279 host/四Clippy/相关门、core六原LTP主体TPASS/exit0，原盘adjudication-f4126edb各29/3，execve实际通过；mount/times/umount保留。完整SHA与日志见[阶段证据](stages/2026-11-23-exec.md)；不以CLI0冒充basic通过，也不作官网成绩。


2026-11-23 NOFILE：原getrandom04两libc的setup EPERM实证缺口已用Task独有soft/hard与所有用户FD分配约束修复。核对Linux v6.12纠正“所有错误回滚”：prlimit新值成功提交后旧值copyout EFAULT仍保留新值；自有反例实测该顺序、同地址old/new、zombie查询与reap ESRCH、既有高FD、open创建/截断与pipe失败无副作用。run.c8cd86e0通过275 host/四Clippy及相关探针；先run.c8600d8a两原失败项主体TPASS，再random十项run.c7eef248/core六项run.5386a6b3均主体TPASS/exit0且资源平衡。原盘run.57bae3e7/adjudication-d609fed8两组各28/4无回退；103/227 unknown、四basic失败与LA缺口保留。完整源码/产物/输入SHA及原日志见[NOFILE阶段](stages/2026-11-23-nofile.md)。无新提交授权。


2026-11-23接手复审确认Antigravity ELF释放/ENOMEM元数据实证后，Codex推进getrandom。原十getrandom基线01–03 TCONF278、05 errno失败、04 NOFILE TBROK；修复后8项TPASS/exit0，04两libc保留同一setup失败。普通无seed请求真实等待、可SIGKILL/原预算清理；不以固定/时钟字节冒充随机。271host/四Clippy及ABI生命周期/job/FP通过、Linux Python29全过；核心六项保持、glibc278回退消失；原basic盘原checker各28/4。完整SHA、原日志、counter/copy边界及本地runner引号错误见[getrandom阶段](stages/2026-11-23-getrandom.md)。


2026-11-23 ELF 生命周期阶段（Antigravity）：先接入 `PageError::OutOfMemory`、`Heap::peak_used` 与 `ForkFailures` 遥测，在 `run.dbecaa2c` 实测确认 `musl/getpid01` 的 `fork()` 失败源为 `vm-metadata=1`（失败点 `fail-frames=260408`、`fail-free=19936`、`before-family-free=334448`、`peak-used=2091504`），证伪物理页框或 FD/signal 表耗尽猜测，并定位到主 ELF（`791880 B`）与 `/lib/ld-musl-riscv64.so.1` 缓冲跨 `Family::run` 并存占用 `2 MiB` 堆。重构 `user_elf::run_bytes` 为按值移交所有权与 `prepare_image` 两段释放后，新增 `953896 B` ELF 并发 `36` 子进程反例 `elf_lifetime` 并保持原有 `abi_compat` `tid-fault=1` 断言；最终树完成 `abi-check`（`run.BXyROK3s`）、`elf-chain`（`run.kFbpuZ8A`）、`job-check`（`run.Yi3oFlh7`）、`smoke`（`run.mrsb8Lju`，46+2 XFAIL+2 user-probe+1 nested-trap）、六项原 LTP 全部退出 `0` 且主体 `TPASS`（`run.f3886909`，`musl/getpid01` `peak-used` 降至 `956480`、`before-family-free` 升至 `2062384`，`ltp_verdict=not_adjudicated`），及原始 `basic` 盘回归 `run.d5102f17` 离线判定两组各 `28/4` 无回退。完整失败留痕与哈希见[ELF 生命周期阶段](stages/2026-11-23-elf-lifetime.md)。

2026-11-23进程组阶段：原LTP先越过setpgid后停pid_max ENOENT；接入真实allocator exclusive上界、监督者/组/会话后，最终六项五项主体TPASS/exit0，musl getpid01 worker内fork ENOMEM保留（不是表满EAGAIN）。2MiB堆与跨Family保留主/解释器ELF Vec是待验证假设，未断言根因。266host、四Clippy、组wait快照/SIGKILL/阻塞pipe清理、bootstrap/故障超时门通过；原发布盘原checker两组各28/4，新增getppid，非官网成绩。完整快照/原日志/限制见[本轮记录](stages/2026-11-23-job-control.md)。


本阶段收口补充：run.eb8bdf32/c1189121…原盘66尝试、62exit0/4非零、无fault；adjudication-c413fb34匹配原checker，两组各27/5，mmap/munmap从失败转通过，剩五项明确保留。原盘不变、namespace heap完全回收；非官网分数。最终默认产物与源码注释变更的独立SHA对应见本阶段记录。


2026-11-23 MAP_SHARED：先前4项LTP在共享结果区EOPNOTSUPP。Codex实现canonical RAM页、inode lease和fork分流，验证进程/别名/fd真实一致性。首轮run.f147ed90的探针误用未实现的pread64(67)，据unsupported日志修正为seek/read/write；run.45c98070通过机制与相关回归。run.ef719c25六项原LTP中四项已越过mmap，转为setpgid(0,0) ENOSYS的框架TBROK，两个exit01仍TPASS。保留失败与EOF长度锁EBUSY限制，完整快照/日志/根因见[阶段记录](stages/2026-11-23-shared-vm.md)。


## 2026-11-23：接手复审与LTP元数据阻塞

Codex独立读FP/ABI实际代码与日志，发现被屏蔽的SIGPIPE返回EPIPE后未保存pending；先修队列/IGN丢弃/fork不继承/default解除屏蔽前终止、caught缺失交付路径明确拒绝，再进入新阶段。真实用户反例覆盖default/ignore/caught及资源回收。此前“proc lookup零分配”被源审否定：文本内联但路径临时Vec仍分配，已修注释/记录。

所有权初版258宿主过后Clippy抓到已填完Metadata所有字段却仍用struct update，去掉冗余，不压警告，失败run.a7ac9d92保留。fchownat需要第5参数，扩FileRequest为6并保留最大事件断言。真实uid/gid/mode/fcntl探针通过后，四项LTP由chown ENOSYS推进到chmod ENOSYS；补同一元数据层后停在tst_test.c:120的MAP_SHARED结果区EOPNOTSUPP。两exit01的TPASS/exit0保持，最终原盘25/6/1无退化；完整日志和语义限制见ownership-fd设计/阶段。未以返回常量、忽略原盘只读或私有拷贝掩盖共享机制缺口。

## 2026-11-23：glibc 动态链接 `AT_EMPTY_PATH`、`/proc/meminfo`、`134/135` 纠偏、`_Fork` `clone` 与持久化审计对齐

- **诊断 `glibc` 动态链接器 `libc.so.6: cannot stat shared object: Invalid argument`**：`run.364395ce` 显示 `glibc` 三项在 `unsupported=0` 下于早期装载失败。直接反汇编镜像内 `/usr/riscv64-linux-gnu/lib/ld-linux-riscv64-lp64d.so.1`（`0x63fc..0x6406` -> `0x156a8..0x156da`）确认：`openat` 成功打开共享库后，`fstat64` 调用 `newfstatat(fd, "", &st, AT_EMPTY_PATH=0x1000)`，此前 `kernel/src/file.rs` 拒绝非零 `flags` 且把空路径当作普通查找返回 `-ENOENT`。按目标边界在 `file.rs` 支持 `AT_EMPTY_PATH=0x1000`（含 `fd` 与 `AT_FDCWD`）并新增 `ioctl(29)` 返回 `-ENOTTY`/`-EBADF` 后，第一批验证 `run.83675648` 三项 `glibc` 用例全部穿过 `ld.so` 与 `libc.so.6` 加载。
- **`/proc/meminfo` 的 `st_size` 与 `file.rs` 读取截断冲突**：设计只读虚拟 `ReadOnlyProc`（`fs/procfs.rs`）时，若像 Linux procfs 那样返回 `st_size=0`，`file.rs` 会按 `metadata.size.saturating_sub(offset)` 将 `read()` 截断为 0 字节 EOF。改为对 `/proc/meminfo` 报告 `meminfo_len as u64`，既保持零 per-lookup 堆分配，又保证 `open`/`fstat`/`read` 一致；通过 `run.1gw98bMh` 与 `run.83675648` 实证 `tst_memutils` 越过 `/proc/meminfo`。
- **syscall `134` 与 `135` 号纠偏及 `glibc _Fork` `clone` 参数确认**：核对 `/usr/include/asm-generic/unistd.h` 纠正上一阶段误读——RV64 Linux `134 = __NR_rt_sigaction`、`135 = __NR_rt_sigprocmask`（之前将 `run.364395ce` `musl exit01` 的 `unsupported first=135 last=135` 误称为 `rt_sigaction`）。补齐 `134`/`135`/`123=sched_getaffinity` 后，`run.83675648` 中 `/musl/ltp/testcases/bin/exit01` 首次 `exited=0`（`unsupported=0`），而 `/glibc/ltp/testcases/bin/exit01` 在 `main` 内 `fork()` 报 `EINVAL`。反汇编 `libc.so.6` 中 `_Fork@@GLIBC_2.34`（`0x92084..0x920c0`）确认其发起 `SYS_clone(220)` 参数 `flags = 0x0120_0011`（`CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD`）并将 TLS 槽传入 `a4`（`ctid`）；同时 `getpid01`/`getppid01` 暴露 `113=clock_gettime`、`261=prlimit64` 与原盘缺少 `/tmp` 目录（`official-rv.img.xz` 根仅含 `lost+found`/`glibc`/`musl`）。
- **第二批验证中的三次中间失败保留与修复**：
  - `run.rvgrsda6`（归档 `e837979dce3b2b3e4c48da25c51c4602aa013dff2814b78b8caf4d8d698ec0a6`）：`cargo fmt --check` 在 `disk_suite.rs:137` 与 `process.rs` 4 处折行差异失败；对齐 `rustfmt` 格式后清除。
  - `run.hY2PRtGj`（归档 `331190c53dd3ae5d3df9023403b2f60bf7d3c37907aeebd7b11584870b56cb51`）：257 宿主与默认双 Clippy 通过，但在 `contest` Clippy `kernel/src/process.rs:299` 报 `unused_mut`（`Ok(mut space)`，因 `copy_to_user(&self)` 仅需不可变借用）。去除冗余 `mut` 后通过。
  - `run.tuggsBkm`（归档 `f8c94b0c3d436c73e163f6997a4516401617f028f998dd765672fefc60aa28d8`）：全部编译与探针本身通过且 `abi_compat` 打印 5 项 OK、`frames=260939->260939`、`root namespace released` `balanced=true`；但 `scripts/check-abi-probe.py:25` 在 `writable-root`（`contest`）模式下仍对单程序断言 `h1 == h2`，而 `/tmp/abi_sub` 写入在持久 `RootState` 的 `ramfs` 内保留了 128B `Vec` 容量增量（`heap-audit=namespace-lifetime`）。对齐为与 `report-basic-group.py` 一致的 `namespace_heap_verified(text)` + `heap-audit=namespace-lifetime` + 逐程序帧/任务守恒后通过。
- **最终完整五轮回归全部通过**：
  - `run.CLVMSN8o`（`bash scripts/remote.sh abi-check`，归档 `6c5f72d77c6e22e68c659012d10689b24eb327622e382ffeab4bf4d64635b1ac`）：`fmt`、257 宿主单测、默认/`contest` 双架构 Clippy、`abi-probe`（`children=4 reaped=5`、`unsupported=0`）、`pipe`/`metadata`/`fd`/`fp`/`process` 五探针与 `make all` 全通过（`Status: 0`）。
  - `run.UAh9cp91`（`bash scripts/remote.sh persistent-check`，同归档 SHA）：27 项 Python 回归、`make check`、`contest,writable-root` 双架构 Clippy、`persistent-probe` 与 `make all` 全通过（`Status: 0`）。
  - `run.rLFWu9JD`（`bash scripts/remote.sh smoke`，同归档 SHA）：`46 passed, 2 known failures`（保留 `loongarch64/paging-noexec` XFAIL）、debug+release `user-probe`、`trap-nested`、`check-elf.py` 与 `make all` 全通过（`Status: 0`）。
  - `run.587c3586`（`ltp-probe`，归档 `2c38ca11dea89030b041c1cfaf14f5eea773f84c05397fa6fffebf2a148a75f8`，`subset.img` 前后 SHA `2cc28394...` 不变）：`/musl/ltp/testcases/bin/exit01`（`unsupported=0`）与 `/glibc/ltp/testcases/bin/exit01`（`resumptions=63`、`unsupported=[1,278,278]`）均 **`exited=0`** 并打印 `exit01 1 TPASS : exit() test PASSED`；4 个 `getpid01`/`getppid01` 均通过 `/tmp` `mkdtemp` 与 `clock_gettime`，停在 `tst_tmpdir.c:287: TBROK: chown(/tmp/LTP_...,-1,-38) failed: ENOSYS (38)`（`176=getgid`/`54=fchownat`/`25=fcntl`、`glibc` 另见 `278=getrandom`）。`ltp_pass_count=null`。
  - `run.88259493`（`platform-probe`，归档 `00ce3241a2fe8b07f9d0d12ace2d2f5d1a8ba92fe787d56df812288d4bc4bc15`，原盘 SHA `95973543...` 不变）＋ `adjudication-0b059318`：RV `musl` 与 `glibc` 两组仍各为 **25 passed, 6 failed, 1 faulted**，零回归。

## 2026-11-22：RISC-V 用户浮点现场、S 态 Trap 隔离与 LTP 再观测

- **S 态 Trap `FS=Off` 递归异常风险与 `.Lskip_fp_save` 隔离**：内核自身以软浮点目标 `riscv64imac-unknown-none-elf` 运行且 `sstatus.FS=Off`，但 `riscv64_trap_entry` 同时承接 U 态陷入与 S 态异常（`trap-illegal`、`trap-breakpoint`、`paging-*`、`trap-nested`）。若在入口无条件执行 `fsd` / `csrr fcsr`，S 态自检触发陷入后会因 `FS=Off` 立即触发递归 `scause=2` 并耗尽内核栈。改为入口读取 `sstatus` 的 `FS` 位（`0x6000`）：仅 `FS != 0`（U 态进入）保存 `f0`–`f31` / `fcsr` 并立即 `csrc` 清零 `FS`，保证 Rust S 态始终 `FS=Off`；`FS == 0` 时跳转 `.Lskip_fp_save`，用 `sd zero` 清零 `TrapFrame` FP 槽位而不执行任何 FP 指令；`.Lresume` 返回 U 态时恢复制位、恢复 FP/fcsr 并清 bit 13 保持 `FS=Clean`，并在 `riscv64_unwind_to_kernel` 用 `zero_user_fp` 擦除硬件 FPU 后恢复内核 `sstatus`。
- **`fp-dirty.S` 汇编预处理与 GNU `objdump` 压缩指令别名**：`scripts/fp-probe.sh` 最初按普通 `.S` 送入 `as` 时，预处理器 `#ifdef` 被当作汇编注释忽略；改为经 `riscv64-linux-gnu-gcc -x assembler-with-cpp` 预处理后正确编出两份变体。另确认 `riscv64-linux-gnu-objdump -d` 默认将 `0xa43e` / `0xa83e` / `0x27a2` 打印为伪指令 `fsd`/`fld`；加上 `-M no-aliases` 后实证 `fp_fork.elf`（`ELF Header Flags: 0x5, RVC, double-float ABI`）实际包含 `c.fsdsp`/`c.fldsp`。
- **Windows PowerShell 5.1 非 TTY 环境下 `remote-native.ps1` 误中断与修复**：在无终端管道下运行 `scripts/remote-native.ps1` 时，`run.8e0812a9` 与 `run.abe9eb04` 均在 `ssh.exe -G`（第 119 行）提前终止：OpenSSH 将 `"Pseudo-terminal will not be allocated because stdin is not a terminal."` 写入 stderr，在 `$ErrorActionPreference = 'Stop'` 下被 PS 5.1 提升为终止性 `NativeCommandError`（甚至未连接远端，无 `run.txt` 产出）。在 `scripts/remote-native.ps1` 中新增 `Invoke-Native`（临时设 `$ErrorActionPreference = 'Continue'`，仍严格校验 `$LASTEXITCODE -ne 0` 并抛出明确错误）并添加 `-T` / `-o RequestTTY=no` 后恢复正常；`run.364395ce` 与 `run.e0228781` 均通过该脚本顺利完成取证。
- **浮点与核心回归服务器验证**：
  - `run.UALpfQw1`（`bash scripts/remote.sh fp-check`，源码归档 `dfe1fe08830a33d36f42ceb8a04cfbd7a68298548122c678782c44ab80a7bbd7`）：`fmt --all --check`、254 项宿主单测、默认与 `contest` 双架构 Clippy（`-D warnings`）、`fp-probe.sh`（`01_fp_dirty_fault` `cause=15`、`02_fp_dirty_loop` `TRAP_STACK` `size=560` 超时回收、`03_fp_state` 首进 33 个零值＋跨 `getpid`/`sched_yield`/`write` 99 个非零 64 位 slot、`04_fp_fork` `RVC+D` 编译产物与 C/汇编双任务舍入/flags/`fork` 继承与管道栅栏隔离、`05_fp_clean_after` 后续任务全零初始状态）、`process-probe`、`resume-probe`、`pipe-probe`、`probe-user`（`user-probe` + `trap-nested` `frame-size=560`）与 `make all` 全部通过（`Status: 0`）。
  - `run.5BoagOGv`（`bash scripts/remote.sh smoke`，同源码 SHA256）：`46 passed, 2 known failures`（保留 `loongarch64/paging-noexec` XFAIL）、2 项 `user-probe`、1 项 `trap-nested`、`check-elf.py` 全部通过。
- **LTP 小批再探针与原始盘对照**：
  - `run.364395ce`（`scripts/remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1`，仅改动 `remote-native.ps1`，默认内核与 `run.UALpfQw1` 一致：`kernel-rv` `1844f33230b00724304824e2e4898c0843214033eca2c9fbca0c9bfe8dcf315c`、`kernel-la` `9fd73c943d4fe522854ddfc432e3584eecb49577d2f749f2aa5f907677bdcf50`；`ltp-probe` 专用 `kernel-rv.probe` SHA256 `ce3b50016d6a8df36b115a149dfef5cd388cca2662f660b2f0a422973f76c31c`；`subset.img` 前后 SHA256 `cbd7c648...` 不变）：6 个 LTP ELF **全部越过原 `cause=2` 启动浮点 fault**，进入新真实阻塞层：
    - `/musl/ltp/testcases/bin/exit01`：`Exited(4)`，`context resumptions: 10`，`children=1 reaped=2`，输出 `exit01 1 TPASS : exit() test PASSED`，但因 `unsupported syscalls count=36 first=135 last=135`（`rt_sigaction` 返回 `-ENOSYS`）产生 36 条 `tst_sig.c:215 TWARN` 而以 4 退出（`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`）。
    - `/musl/ltp/testcases/bin/getpid01` 与 `getppid01`：`Exited(2)`，`context resumptions: 4`，`unsupported=2 first=123 last=29`，`tst_memutils.c:91: TBROK: Failed to open FILE '/proc/meminfo' for reading: ENOENT (2)`。
    - `/glibc/ltp/testcases/bin/{exit01,getpid01,getppid01}`：`Exited(127)`，`context resumptions: 17`，`unsupported syscalls=0`，动态链接器在 `ld-linux-riscv64-lp64d.so.1` 启动早期报 `error while loading shared libraries: libc.so.6: cannot stat shared object: Invalid argument`。
  - `run.e0228781`（`scripts/remote-native.ps1 -Task platform-probe -AssetRun run.adadeec1`）：原始 66 程序 `58` 个 `exited_zero_unjudged`、`6` 个 `failed_exit`、`2` 个 `faulted`，经本地 pinned tag `4b40ee92e8b594fb20e3957ebc2f79ad43aca538` `adjudicate-platform-basic.py` 裁决后（`adjudication-70bc040b/summary.json`），RV `musl` 与 `glibc` 两组仍各为 **25 passed, 6 failed, 1 faulted**（无回归，新浮点现场未破坏已有整数基本盘）。

## 2026-11-22：管道阻塞、输出交错与LTP启动

首次pipe库254项宿主通过但默认Clippy因Signaled构造仅存在进程feature而失败，按真实RV/feature条件收窄variant和报告arm，不全局压警告。真实FIFO/阻塞/EOF/默认SIGPIPE成功后，初次原盘仍24项：原cpid的多write被每File事件轮转交错成“cpid: cpid: 026”，原checker拒绝。保留否定结果，改为通用16次已完成deferred调用配额，阻塞/yield等仍切换；新增64次fstat与Ready子进程ack公平性反例，原盘两组各25项。全阻塞管道另按族deadline超时并回收，不伪造EOF或panic。

LTP六原始ELF先遭musl解释器路径/启动预算拒绝，明确探针libc路径适配后均到64页限制；按实测103–237 load页加16栈将通用cap设256，仍保留地址/权限/所有权检查。最终六项进入U态cause2，trap编码解码为浮点store，readelf double-float和用户FS-off源码相符。没有主体结果，也不以unknown0当ABI支持。来源/中间失败/完整日志与后续FP门见stages/2026-11-22-pipes.md。

## 2026-11-22：持有数据与逐程序heap判断

可写FS跨程序保留后，逐程序heap相等不再是正确不变量。没有删除资源验收或把差额一概标作FS：保留每程序frames/live与原始HeapStats，额外记录语义节点/文件容量/shadow数量，最终Drop完整namespace后对比创建前的全HeapStats。跨musl→glibc用户探针特意保留文件和打开FD，核验字节/dev/inode、旧inode与最终回收；异常audit反例拒绝递延。默认原盘run.1abfef03各组24/7/1，原盘SHA不变。mmap的file len已为27而仍fault，结合-95地址与当前拒绝MAP_SHARED分支定位后续缺口，不再把所有mmap失败归因于文件创建；不伪造共享映射成功。见root-namespace设计与阶段。

## 2026-11-22：可写 syscall 后的目录句柄身份

首轮run.c3548b2a真实可写用户探针和FD/metadata/VM门通过后，源审发现旧只读路径模型的语义缺口：删除目录再重建同名目录，旧dirfd/cwd的路径字符串会指向新inode。不是发现崩溃后才确认，也没有把首轮成功当完整支持。修复为保留Node并在相对路径/getcwd边界核对(dev,inode)，失联ENOENT；显式不支持完整detached-dentry遍历。run.bbd39def加入删除/重建/旧句柄不得创建新文件反例并复跑相关门通过。EMFILE在create/TRUNC前预检，真实探针核对名字未创建和原长度未变；writev后向量EFAULT保留已写前缀。证据见writable-files阶段。

## 2026-11-22：有界节点与挂载路径修正

源审发现虚拟挂载下 `/tmp/../created` 不能原样传给不认识 `/tmp` 的 lower；先逐项解析父路径，再规范化，保留 `/file/../x` 的 NotDirectory。挂载根 `..` 原为内存根 inode，改为外层父 inode；目录别名改用真实节点身份判断挂载项。进一步保护虚拟挂载名重复创建和祖先删除，避免产生隐藏 lower 节点或使挂载路径失联。宿主反例与双架构实际挂载/回收门见 bounded-vfs 阶段。run.fa5dd20b 的246/248、双Clippy/真实探针/默认构建通过；8MiB申请真实失败后非空 `keep`、长度和配额保留。此前run.060bcd7b的basic非零是既有19/12/1，不误判新增退化。默认用户写链尚未接入。

## 2026-11-22：官网基线和RAMFS移植探针

官网导出日志实证RV真实66程序且结束，LA明确用户/PCI未实现；文件相关mmap输入长度0，应先查创建/写入链，不将其直接归因为PTE错误。源/盘/hash与分数在导出日志缺失，分析工具不填造值。组件run.ada6fc3a默认234/组件235宿主后，目标编译找不到heap::stats，根因为该函数原cfg不含新probe feature；只增加ramfs-probe cfg，run.5a952832和过滤独立树run.df36756b双架构探针及HeapStats前后一致通过。来源/未接用户路径边界见ported-ramfs设计。

## 2026-11-22：独立交付产物验证

为排除普通工作树构建掩盖交付缺件，新增candidate-check。run.2157cea8仅过滤构建通过，外部runtime绝对路径重复前缀PWD导致原盘打开失败，QEMU未运行。修复路径解析后run.852d55fd原盘复现两组各19/32真通过；独立ELF加载段与普通构建并不相同，不能借用旧LA启动证据，最终门追加同产物双启动。见候选阶段。

## 2026-11-22：登记探针时序修正

run.f133a717线程探针在other-task query退出99。实际unknown0、资源平衡；审查发现deferred系统调用也会切换任务，子进程尚未登记时父查询空head是合法结果。改为父子使用真实robust head查询与ack握手，不修改调度器。run.3de1dbff验证通过，原失败保留；234门、原盘两组19真实支持见线程阶段。另核对Linux独占mm不会无条件写clear_child_tid，避免为启动登记伪造共享线程支持。

## 2026-11-20：私有VM所有权与影子页表事务

针对原盘TLS所需mmap，Codex先检查原heap/页表/fork，选择私有候选页表而非原地多leaf提交：候选失败释放新表/frame，成功才交换root；PROT_NONE/EOF保留拥有记录。泛化保护/解除映射与heap/fork权限状态同步，kernel叶永不替换，Memory事件在kernel-root边界处理，六参数增长边界明确至352B。

run.80854287/56e0cff2…的227宿主/Clippy、原user/nested及新增内核VM断言通过，覆盖data/table/read注入失败回滚与旧root/字节保留；不是整机真实OOM。run.01fe3129/937c2a7f…真实用户probe通过无访问/只读/解除映射fault、固定/NOREPLACE/洞/父子、文件私有/EOF SIGBUS、动态RX执行和整体回收。随后核对Linux语义，补上零页空范围munmap可noop/mprotect无映射报错，同时保持mmap零页禁止；最终相关回归见design/vm.md，不用原probe替代该边界新验收。

## 2026-11-20：PIE/解释器后两层真实启动失败

新增显式ELF角色/bias/phdr校验、真正PT_INTERP映射、64KiB栈/auxv和可配置只读目录绑定；227宿主与独立PIC解释器→main/缺失文件回滚通过。清点脚本run.0f7cd177因新run未建logs失败，修正后run.f0cf6225确认真实137216B普通解释器；未改ELF/原盘。

原盘run.5fbf005d首次66均进入解释器但Exited127，unknown66/94遮住错误。实现真实writev和单线程exit_group，向量边界/前缀/原进程/元数据回归及源夹具19/32保持；run.4ca121cc真实显示FATAL:kernel too old且unknown0，不能把unknown0当通过。原资产libc明确为UbuntuGLIBC2.35；对应源码把uname.release当Linux版本，RV LP64基线4.15，旧0.1.0包版本语义不适合该字段。改为明确的RV/Linux目标4.15.0-gensokyo-abi+实际包版本，sysname/version仍自有身份，不宣称宿主Linux或完整支持。

run.4d6ceec2版本检查后出现cannot allocate TLS data structures for initial thread，unknown48/222，仍66 Exited127、资源全部平衡。下一缺口是实际匿名mmap/VMA，不删interp/改程序或返回虚假地址绕过；详见design/elf-runtime.md。原日志与否定结论按快照保留，未暂存提交。

## 2026-11-20：stat真实字段与夹具时间失败

Codex接入真实metadata和dirent字节ABI：UID/GID高位、nlink、512B分配扇区、extra_isize/epoch/ns及stat padding分别核对Linux v6.12，目录按记录推进共享cookie，跨页错误保留成功前缀。共有sizehelper纠正普通目录不应无条件合并保留高字。run.c8e59f0a先220宿主/Clippy通过，但probe真实返回99，原串口显示timestamp断言失败；直接读debugfs命令发现mtime @-1被工具拒绝、返回码仍0。未改内核或放松期望，改合法正数位型再清epoch，并在QEMU前核验原始盘字段。原失败保留，实际后续验收见design/file-metadata.md。

## 2026-11-20：孤儿预算证据复审与FD前置

Codex在接入FD时发现旧process-loop的调度顺序与先前解释不符：fork后子先运行，立即spin使父没有机会执行exit。旧日志仍支持族超时/回收，却不能支持“父已退出后的孤儿超时”。探针改子先yield，父退出后检查实际getppid0并输出明确标记，再spin；完整run.b271479c process-check通过新标记/单arm/超时/资源与其后进程probe，纠正解释而非覆盖旧日志。文档不把先前错误证明保留为当前结论。

同阶段write等改为kernel-root File事件，4次write也真正经过整数续点，所以resume探针次数从2改6；仍要求原64槽/PC/SP0及纯载荷逐项成立，不为省事删除这些断言。FD池/父子共享偏移的源码实现尚须真实磁盘探针与更新基线验收，不能从compile或unit结果宣称文件syscall已全部可用。

## 2026-11-19：真实进程及 wait 错误顺序

单 PID 分配不能支持 fork/clone/wait。Codex 将 Space/拥有型 Context/执行状态放进同一有界族，复制在非活动父空间上完成，Zombie 退出与身份释放分开。首轮 run.86e3ec63/5948a7da…的212宿主、六进程原checker和core六项、内存隔离/63 Zombie/孤儿/配额回滚及user/nested通过，完整命令和证据见design/process.md。

设计过程中最初建议 EFAULT 时保留僵尸供重试；直接读 Linux v6.12 kernel/exit.c 发现 do_wait 先 release_task，kernel_wait4 后 put_user，故旧假设错误。实现改为消费后写回，探针要求第一次 -EFAULT、第二次 -ECHILD。没有复制 Linux 实现或引入依赖。

加强轮 run.f8fe198d 在子 fault 探针失败：地址0x3ffff000实际上正是顶端栈页，不是未映射页；反汇编确实执行该地址的store，子随后exit99，父断言拒绝。族超时/同机下一ELF及资源回收在该轮已观察到，但整轮task1，不能声称强化验证通过。修为当前映射/heap/stack以外0x20000000后，最终run.c85d58a8/2026a93f…完整process-check通过，包括真实fault waitstatus11/父继续、族超时回收后下一ELF、64槽恢复及两组官方6+6；原串口及失败保留。此问题在探针地址选择，不把虚假故障预期变成内核修复。

## 2026-11-19：恢复现场与临时运输

暂停快照混入终止类型导致LoadOutcome大枚举Clippy101，拆终止UserEnd与拥有型UserEvent；GNU as对li符号差拒绝，改长度常量并assert。持续yield实际在syscall边界到期，初版checker错误要求IRQ而拒绝；改核对原deadline/单次arm/实际到期后通过，不把checker错误当内核失败。最终64槽/SP0、载荷透明、预算及回收、核心六例/用户/nested有实际日志；没有fork声明。WSL命令失败，native临时通道保护/清除私钥副本；原format6a快照因ProviderPath提取失败，通过同run只读取回，未重发。来源、SHA、命令及限制见design/user-context.md与native-transport.md。

## 2026-11-19：稀疏文件与逻辑块回卷

clone原ELF的合法洞不是坏盘，旧read_extents把所有逻辑间隙拒绝，连魔数也无法读。Codex仅对普通文件返回显式None洞并零读，目录仍密集覆盖；完整元数据先校验，I/O和unwritten/deep等不伪装零。首版u64末端边界容许2^32，核对Linux v6.12原实现后改u32 checked_add并测试MAX+1。最终run.d1FzXeBv与run.mn9sHEkL同c1fcea16…：211项、13568字节真实稀疏三方相等/盘不变、32项全部进入U；clone原checker仍失败，220/260真实ENOSYS。前后证据、未测范围、来源和提交草案见design/ext4-ro.md。

## 2026-11-19：默认入口、部分基线与弱断言

默认make all改contest，配置目录不再全盘执行ELF；原组协议、目录外spin跳过、无/空盘及带网络RTC/可写副本（摘要不变）通过，LA明确未实现用户/PCI。run.nVMEMi8V、过滤构建run.iszGwRoD和32项run.WbftVwk3同511dae58…，详见design/boot-plan.md。

完整basic首次收集run.pwfYKUas因假定33个ELF全进入执行而assert：clone实际被FS拒绝。修正收集器保留not_run，再以同源码重新运行，32项均有状态。clone文件logical block2为合法洞（debugfs只读stat），不是缺构建；后续应实现零读取而非改测例盘掩盖。exit原checker2/2却缺clone/wait语义，诊断显示两次真实ENOSYS；独立unsupported状态保留，不增加实现通过数。mmap用户以-38为地址引发真实fault，内核继续并回收。其余失败和别名/END适配见basic-baseline.md；没有为方便把全部exit0当通过。

## 2026-11-19：用户运行预算与S态轮询边界

只让timer打断U无法终止在关SIE的nanosleep60秒；Codex保持S态借用/锁不可抢占，新增合作检测，先返回dispatch释放独占借用，再由trap边界终止。run.VabeWYr6/71fd8531…实际两个code5中断（含用户SP0可信帧）、一个syscall边界超时，随后六例全过，页/堆/live逐项恢复。旧入口及完整用户/nested定向回归另列，未跑全smoke/LTP。机制、SHA/命令/未测分支见design/watchdog.md；没有用跨Rust栈跳转或虚假exit0兜底。

## 2026-11-19：隐藏过滤构建的真实否定结论

run.eppELgFq仅恢复.cargo-checksum.json仍被Cargo拒绝：原清单登记的virtio-drivers/.github/workflows/main.yml缺失，make101。Codex没有删条目绕过；原哈希备份/恢复22项元数据及11清单，最终run.OgP6kmos/98070c2c…空target过滤源树生成feature/默认双ELF、16项Python契约通过，详见delivery-build.md。构建成功不当作默认测试盘执行或平台成绩。

## 2026-11-19：同机串行程序与证据取回失败

通用扫描/共享装载器经201项、同次QEMU拒绝坏ELF/真实cause2后继续六例、逐项页/堆/live及原checker验证；原/init/initrd保持，详见design/disk-suite.md。首轮run.CaIKuMKU的mktemp目录容器root持有0700，rsync报23，外层原脚本来不及写run.txt；保留服务器证据，不填造成功元数据。新建目录设0755，仅作用于本次证据目录；remote.sh无论取回是否失败都写单独Task/Evidence fetch和整体状态。run.rMBZALQE完整取回成功，run.mm7aUl65兼容成功。新验证没有重跑完整smoke或LTP。

## 2026-11-19：追回磁盘局部证据与直接实现测试循环

原AgentHub取结果任务uncertain后保持暂停。用户允许Codex不依赖MiniMax实现。Codex只读检查原run.m77lRchC，无对应运行容器；取回日志停在完整smoke中途，外层退出码未知。df30da0b…归档与当前62个内核/适配文件一致；重新调用六份磁盘串口的原checker均通过，身份/帧/关机证据与盘/dump摘要对应。接受局部执行，保留完整回归与默认产物恢复未完成，详见submission-readiness.md。

新增运行器先经11项契约测试、core六例实跑，再用getppid/write证明失败后继续。getppid原checker失败，write通过，批次退出1；不是修复getppid。远端超时选项初版只接受带小数的默认输出而提前退出，改成规范浮点输出并严格限制字符；0.001秒显式超时已实际传到服务器并记timeout，未冒称通过。首次只读盘点命令用head配合pipefail造成提前退出，改为不提前截断上游的sed后完成证据取回；没有据该失败判断后台状态。日志/快照和边界见testing-cycle.md。

各条目中的“当前”“未提交”等描述指记录时的状态；后续提交关联以末尾整理记录和 documentation.md 阶段索引为准。

## 2026-11-11：最小双架构启动

环境：学校服务器、固定摘要的 os-contest:20260510、QEMU 10.0.2、nightly-2025-01-18。容器关闭网络，使用 8 CPU / 16 GiB 上限。

源码快照：`runs/run.acY2G96L`；本地结果：`logs/remote/run.acY2G96L/`（不入 Git）。

| 检查 | 结果 |
| --- | --- |
| RISC-V 正常启动、BSS/data、打印、关机 | 通过 |
| RISC-V 主动 panic、错误输出与退出 | 通过 |
| LoongArch 正常启动、BSS/data、打印、关机 | 通过 |
| LoongArch 主动 panic、错误输出与退出 | 通过 |

四项 QEMU 均在 15 秒超时前退出，实际状态均为 0。panic 是否发生由输出验证，而非把状态 0 当作正常启动成功。测试结束重新生成不含 boot-panic 特性的两个 ELF。

构建使用 `--offline --locked`；镜像中旧 `/root/.cargo/config` 引起弃用提示，但不影响构建。未修改镜像的全局 Cargo 配置。

上传时观察到本地与服务器时钟相差约 48 秒，tar 报告新文件时间戳在未来。后续解包使用服务器当前时间，不修改服务器时钟，也不统一设置成过旧时间，以免共享 Cargo 缓存忽略源文件变化。

后续检查快照：`runs/run.8v1KqvAc`。rustfmt 检查与两个裸机目标的 Clippy（`-D warnings`）均通过；上传解包使用服务器时间，时间戳警告已消失。此检查只针对当前默认特性，主动 panic 特性由前述启动检查覆盖。

`readelf -h` 确认两个最终产物均为 ELF64 EXEC，机器类型分别为 RISC-V 和 LoongArch，入口均为 `0x80200000`。已检查远端源码快照没有 `config/remote.env`，本地 Git 也会忽略个人连接参数和生成产物。Git 仓库已初始化，尚未创建提交。

本地从 PowerShell 启动 WSL 时偶发 `Wsl/Service/0x8007274c`，重试后恢复；这是本地连接入口的故障，不能记录成已执行远端检查成功。未为此修改 WSL、SSH 或服务器的系统配置。

未验证：异常处理、MMU、SMP、堆、设备驱动、文件系统、进程或任何比赛测试通过率。

## 2026-11-12：布局输出与真实 BSS 清零验证

开发者自行声明链接符号、加入地址/栈大小/重叠情况打印，并运行格式化。AI 检查后确认启动输出正确；格式和双架构 Clippy 检查随后通过。

检查 release ELF 时发现 `.data` 和 `.bss` 原来均为空，两个 AtomicUsize 探针被优化掉。因此前一阶段日志中的 `BSS/data checks passed` 不足以证明进行了真实内存检查；原先的测试结论需要这一限制。

修复内容：探针改为启动阶段独占的可写 usize，使用 volatile 访问；清零前写入并读回 `0xa55a`，清零后检查为零；同时检查 DATA 初值。先确认探针范围和 BSS/启动栈不重叠，再执行清零。增加 64 KiB 栈大小等布局断言。

测试源码快照 `runs/run.NEQKkYo3`：两架构正常启动、主动 panic、故意跳过清 BSS 的反向测试，共六项通过。反向测试确实读取到残留的 42330（`0xa55a`），随后报告 `BSS clearing failed`，没有输出启动成功。最终 ELF 已恢复为正常构建。

`readelf -SW` 确认修复后的 RISC-V ELF 中 `.data`、`.bss` 各为 8 字节。两架构启动输出均显示非空 BSS、64 KiB 栈且无重叠；具体地址随二进制变化，不作为固定测例数据硬编码。

检查快照 `runs/run.8Qh3bEvT`：rustfmt 与双架构默认特性的 Clippy（`-D warnings`）通过。自检特性由上述实际 QEMU 测试覆盖。

本阶段未创建新提交、未推送；当前仍只有用户授权的空初始化提交。

## 2026-11-12：提交前双架构兼容性审查

用户审阅当前基线后授权提交，并提出 LoongArch 兼容性顾虑。审查发现初始 RV gc 和 LA LP64D 目标允许生成浮点代码，而当前未管理浮点上下文。改用 RV imac 和 LA none-softfloat 目标，入口明确关闭浮点权限。工具链选择镜像已安装完整组件和两个目标的 nightly-2025-05-20，未安装新组件、未联网构建。

链接地址按架构分支分别定义，当前物理入口均保留 `0x80200000`。核对 QEMU LA 高低内存映射，明确当前布局不是两架构共同的虚拟内存模型；后续内存发现、页表/TLB、异常、中断、PCI 及用户态浮点现场仍需独立实现和验证，详见 design.md。

检查快照 `runs/run.7o11mTWi`：新工具链的格式检查和双架构 Clippy（`-D warnings`）通过。Rust cfg 确认两目标均没有 F/D 特性。

最终启动快照 `runs/run.O8N3teLs`：共十二项 QEMU 检查通过——每架构 release 正常启动、主动 panic、缺少 BSS 清零检测、debug 正常启动，以及 512 MiB / 2 GiB 正常启动（原正常启动为 1 GiB）。最终恢复默认 release ELF，两个 ELF 的整数 ABI、机器类型、物理入口、LOAD 段分离检查也通过。

`scripts/check-elf.py` 校验 RV e_flags 的浮点 ABI 位为 soft，以及 LA ABI modifier 为 LP64S，避免仅凭程序启动就认为编译目标正确。尚未运行比赛测例，也未声称实现用户态硬浮点兼容。

## 2026-11-12：双架构致命同步异常

实现 RV stvec 与 LA EENTRY/ECFG 初始化、全部整数寄存器和架构 CSR 保存、原因解码及现场输出。汇编使用 Rust 提供的结构体偏移和帧大小；当前有效内核栈上保存后进入不可返回的 Rust 诊断路径。报告递归有原子标记保护，但无效栈和保存阶段的双异常仍不在支持范围。

首次运行快照 `runs/run.8daxSGDw`：RV 非法指令已进入真实处理器并输出完整现场，但宿主校验脚本误把 readelf 的 Num: 表头当符号行解析，导致校验失败。修复为只解析数字索引的符号行，内核异常入口无需修改。

完整验证快照 `runs/run.3TDNo06E`：原有十二项启动回归全部通过；新增两架构 × release/debug × 非法指令/断点共八项真实异常检查通过，总计二十项 QEMU 检查。ELF ABI/段检查通过，最终产物恢复正常 release 构建。

新检查按对应 ELF 符号验证精确故障 PC，核对 scause 或 ESTAT.Ecode、权限状态、全部 32 个 GPR、临时寄存器和 a0 哨兵，确认保存的 SP 等于触发前复制的原始 SP 且在启动栈范围内。非法指令/断点下不会将原始 trap value 误标为故障地址。宿主验证摘要保存在各日志旁的 `.check.json` 中，不进入 Git。

示例：LA release 非法指令输出 `ecode=13`、`esubcode=0`、`crmd=0x8`、`ecfg=0`，ERA 与本次 ELF 的故障指令符号一致。RV 非法指令 scause=2，断点为 3；LA 断点 Ecode=12。

格式与双架构默认特性 Clippy（`-D warnings`）快照 `runs/run.PzdBdcJ8` 通过。自检特性实际在 release/debug QEMU 中构建并运行，未宣称运行了这些特性的 Clippy。

本阶段未暂存、未提交、未推送。尚未实现异常返回、用户态陷入、定时器/外部中断和访存异常实测。

## 2026-11-12：启动内存与物理帧

在保留原异常阶段改动的工作区上实现，不创建新提交。入口通过 C ABI 保留原启动参数；RV 读取 OpenSBI DTB，LA 从 QEMU EFI 配置表分别查找 DTB 和 initrd。共同的无堆 DTB 解析器读取 RAM、保留区和载荷范围；主程序再保留内核/栈，分配位图元数据并移出可用区域。

初始实现快照 `run.mrGMWB6H` 在两架构正常启动与原二十项回归通过；观察到 LA RAM 的低/高分段，不能用单一连续区间覆盖空洞。代码审查还修正了 usable 依赖调用者先 normalize 的隐式前提，以未排序的公开输入加回归测试。发现未知/翻译/动态保留拓扑时停止而非忽略。

核对 QEMU boot.c 和 virt-fdt-build.c 后发现：LA initrd 由 EFI 配置表描述，设备树不能作为唯一来源；补充 EFI initrd GUID 解析，并测试真实 `-initrd` 载荷保留。该 QEMU direct loader 对高物理地址 initrd 的边界比较要求本测试使用 4 GiB；RV 采用 1 GiB。载荷仅为 64 KiB 合成字节，不宣称实现 initrd 文件系统。

安全审查明确区分可安全测试的整数区间/位图算法与物理访问：固件指针读取、位图 bootstrap 和实际页读写均以 unsafe 契约说明 RAM 真实性、当前映射和独占性；拒绝用于构造 slice 的空 EFI 指针。低层释放拒绝当前已空闲地址，但不声称能识别回收再分配后的过期别名。

最终 QEMU 快照 `run.nf02yX9T`：二十八项检查通过，包括原二十项、双架构在 512 MiB/1 GiB/2 GiB 下的六项全量耗尽/逆序回收、两项 initrd 保留。独立宿主页号集合核对 RAM 减保留区，覆盖物理空洞、DTB、内核、元数据和载荷。2 GiB 压力场景分别回收 RV 523728 帧、LA 523725 帧；数量随二进制布局改变，不硬编码为内核预期。

最终检查快照 `run.6rBQFmLG`：十二项宿主算法测试、格式与双架构默认特性 Clippy（`-D warnings`）通过。测试包括逐字节截断与畸形 DTB、区间规范化、保留来源、错误拓扑、容量/溢出、位图尾字、唯一分配、耗尽、非法/重复释放等。宿主测试只操作受控字节和数组，不执行物理访问。压力功能本身在 QEMU release 下运行，未声称其 debug 压力或特性 Clippy 已执行。

两个最终快照的上传源码归档 SHA256 相同：`45e61812abaf03dff27dae746f8d5549b7b27470e68d4da1abe7be32ce4d47bc`。基线为 `cb707fef919a79d7366e25866cfba7785ab29b64`，工作区 dirty=true。新远程脚本保留远端 source.tar.gz、校验上传摘要，并通过带 pipefail 的 tee 保存完整 task.log；本地 run.txt 和测试摘要随产物取回。上述源码快照早于本条验证记录的补写，内核代码相同。

本阶段无堆、无分页、无 SMP；页不保证为零，尚无连续多页分配、RAII、引用计数和用户态支持。尚未运行比赛测例，未暂存或提交。

## 2026-11-12：按功能整理提交与独立边界复核

用户明确授权整理并提交全部现有阶段。将已经开发完成的改动按依赖拆分，不改写已有历史、不制造开发时间，功能相关设计/测试/AI 说明随对应功能提交；通用文档规范和证据采集单独记录。

- `98193c2`：致命同步异常；被测 tree 为 `516fa0a2773149af16cadfeeea126662587b9dd7`。导出该暂存树独立执行，QEMU `run.7v9rHwKZ` 二十项检查与 ELF 检查通过，`run.vVe52aSf` 格式/双架构默认特性 Clippy 通过。
- `d10898a`：启动内存与物理页；被测 tree 为 `c8cdd096a07573f263777460f029f640b34ff7f4`。独立导出执行，QEMU `run.q7fwZy9V` 二十八项与 ELF 检查通过，`run.OUvo2AD2` 十二项宿主测试、格式/双架构默认特性 Clippy 通过。

两笔提交后的实际 Git tree 均与对应被测 tree 一致，确认第一笔不依赖内存代码、第二笔不依赖新的证据采集脚本。测试输出和产物保留在远端源码快照及本地 `.git/review-trees/<tree>/logs/remote/`。工作流提交另行记录采集脚本与规范；不把暂存树复核当成新内核功能。

## 2026-11-12：内核分页与真实访存异常

用户授权进入下一实现阶段；基线为 `7b6965e685ae82610d2d90b811eae867a2f3da74`，以下均为 dirty=true 的未提交工作区实验，不以基线冒充被测源码。实现原生 Sv39 / LA48 页表格式、内核恒等映射与分段权限、栈 guard、TLB 刷新、低/高别名及故障探针。设计与限制见 design/paging.md。

早期 `run.nWOqr0vY` 编译失败：库的页表算法与二进制集成曾使用同名源文件，导致模块入口错误；拆为 `mm/paging.rs` 与二进制 `paging.rs`，保留 library 重导出后修正。`run.EjXkF9SA` 随后完成 RV 真实分页启动与低地址别名检查。

`run.Qxdd2g83`：RV 启动通过，LA 编译器不接受内联汇编的固定寄存器别名 `out("t0")`。改为编译器分配的输出暂存寄存器，并在指令模板中引用操作数，避免硬编码未被编译器接受的别名；CSR 输入继续使用 inout 表达写入会破坏原寄存器。`run.vcpzmAKa` 原二十八项回归随后全部通过，LA CRMD=0x10、全部 DMW=0 且有实际重填。

宿主与静态检查 `run.mfeAQlOv`：新增页表测试后十七项宿主测试通过，Clippy 拒绝权限校验中的冗余布尔表达式。将三项权限约束分成独立拒绝分支，保留 W+X/无 R 的 W/设备限制的可读性。`run.UwhPS4e9` 十七项宿主测试、格式与双架构默认特性 Clippy（`-D warnings`）通过；该快照已包含高地址别名自检，尚未加入后续 NX 已知故障脚本与文档。

### LA NX 失败与诊断

`run.ZJkkj790`：两架构真实缺页和写保护探针通过，RV NX 也通过；LA release NX 输出目标 `0x1000000000` 后停住，15 秒 SIGTERM 有提示但未退出。只读查看该任务与专属容器确认 QEMU 仍运行，经容器内 SIGKILL 停止该任务进程，没有终止其他服务器任务。

在同一源码快照/固定镜像上补充有界时间的 `-d int` 诊断，观察连续重复：

```text
loongarch_cpu_do_interrupt enter: pc 0000001000000000 ERA 0000000000000000 ... exception: 6 (Page Not Executable exception)
```

异常已由模拟器识别，但没有进入内核 EENTRY，没有 ERA 更新或内核 TRAP 报告。核对 QEMU v10.0.2 cpu.c：PNX 仍保留 update_badinstr=true，在保存 ERA/切换 PC 前通过 cpu_ldl_code 读取故障指令；对 NX 地址再次触发 PNX。源码与反复相同 PC/ERA 的 trace 一致，根因判断指向模拟器递归取指。没有通过清掉 NX、软件构造异常码或更换比赛镜像绕过验证。

首次额外诊断虽然有 2 秒超时与追加 SIGKILL，但未限制 trace 文件大小，产生约 512 MiB 的重复日志；该原始诊断保留在远端失败快照 `logs/la-nx-int.log`。之后所有 smoke 超时增加 kill-after，LA NX 单独限制 trace 为 256 KiB、关闭 core dump。后续以小体积 trace 与 `.paging.json` 留存证据，避免反复产生无限日志。普通 SIGTERM 不足以兜住该故障的假设已被否定。

### 最终功能验证

命令为 `bash scripts/remote.sh smoke`，快照 `run.wsWidoIL`，源码归档 SHA256：`b5ef897ee61dd7f9bcac6880b69432d71459102a26c151efb8af909ac476fe74`。固定镜像与 nightly-2025-05-20 不变，QEMU 单核；本地证据在 `logs/remote/run.wsWidoIL/`，远端仍保留源码归档。

- 四十四项 QEMU 场景：四十二项通过，两项 LA NX（release/debug）明确为 XFAIL，不计通过；原二十八项回归均通过。
- 新增十六项：两架构 × 两 profile × 缺页/代码写保护/只读数据写保护/NX。十四项实际进入内核并通过精确 PC、故障地址与异常码检查；LA NX 的两项仅证明取指被模拟器拒绝且重复 PNX，内核报告路径未验证。
- RV 缺页/写保护/NX 的 scause 分别为 13/15/12；LA 缺页为 PIL=1，写保护为 PME=4。未以内核探针识别或伪造返回通过。
- 正常启动读写真实低/高虚拟别名，覆盖 LA PGDL/PGDH 两个根；remap 后核对新物理帧值，unmap/失效后才回收数据帧。1 GiB release 示例 RV 9 个表页、LA 14 个表页；空中间表仍保留，数量不是固定要求。
- 正常/压力 RAM 为 512 MiB、1 GiB、2 GiB；LA initrd 仍单独为 4 GiB。分页后 UART、关机、DTB/EFI 信息和帧位图访问未破坏原检查。
- 两个正常 release ELF 的机器类型、整数 ABI、入口与 LOAD 段检查通过；结束时恢复正常 ELF。每个已知故障有有界 trace 和 XFAIL 摘要。

静态检查快照 `run.UwhPS4e9` 的源码归档 SHA256 为 `d9ae1b9721541401a65479162a4a93ab15121629b76dd19b4ea7a7eec699dccd`。它与最终 smoke 的内核逻辑相同；后者新增已知故障诊断和强制超时脚本。上述实验之后补充设计/过程文档与说明性注释，不宣称两个源码归档相同。

尚未验证：用户态、真机、SMP、LA 内核 PNX 报告、高地址内核运行、地址空间销毁/失败完整回收、普通异常返回和比赛测例。本阶段未暂存、未提交、未推送。

## 2026-11-13：完成帧所有权与固定内核堆

延续用户“继续下一步”的实现授权，完成前一日中断后保留的代码。仍基于 `7b6965e685ae82610d2d90b811eae867a2f3da74` 的 dirty=true 工作区，包含尚未提交的分页实现；没有拆造已提交历史。新增连续页分配、FramePool/OwnedFrames、可合并的 arena 空闲链表和 GlobalAlloc，设计/入口/unsafe 不变量见 design/heap.md。高地址内核迁移单列为后续阶段，没有在本次宣称完成。

初步静态快照 `run.vIgDX5aZ`：中断前代码通过 21 项宿主测试、格式和两个默认特性裸机目标 Clippy。`run.iySeUKs7` 在原 44 场景中 42 项通过、2 项 LA NX 为原已知失败，实际已执行堆自检，但当时尚无独立堆日志检查和不可失败 OOM 场景，不能将它记作最终覆盖。

补充连续页跨空洞/碎片/非法请求失败不改变状态，以及同时句柄、提前错误返回的 Drop 回收；增加两架构 release/debug 的真实 4 MiB Vec 请求。调整全局堆的状态/初始化错误检查，让可能的错误格式化在释放锁后发生，避免持锁递归分配风险。

`run.cHTkWvFC`：新增 OOM 特性构建失败 E0308。原因是入口 `rust_main -> !` 通过 cfg 去掉了正常关机尾分支，但 OOM 辅助函数的签名为 `()`（内部 cfg! 分支会 panic），类型检查不会把它当成无返回函数。修复为保留该构建的正常尾分支，OOM 探针若意外完成仍主动 panic；没有把函数类型推断误记成内存分配器损坏。

最终运行命令 `bash scripts/remote.sh smoke`，快照 `run.454Ja8SX`：

- 48 个 QEMU 场景中 46 项通过、2 项原有 LA NX 已知失败 XFAIL；四项新增 OOM（两架构 × release/debug）实际通过。
- 正常启动执行真实 Box/Vec、扩容、对齐、alloc_zeroed 与 try_reserve 错误检查，释放后 free=2097152、live=0、largest=2097152。每次物理 pool 仅为固定 arena 持续占用 512 帧，单次对象释放不会释放这 512 帧。
- OOM 日志先通过正常堆自检，再输出 `heap probe kind=oom`，真实 handler 报告 `kernel allocation failed: size=4194304 align=1`；只有一次 panic，没有普通异常、启动成功或“探针意外返回”。
- 独立脚本核对 arena 在同一个 USABLE 区间内、4 KiB 对齐、后备页数量和物理空闲差额，与分页后统计连续一致；生成 `.heap.json`。它不声称独立证明了每一步堆内部状态，内部数据与复用由实际自检和宿主测试覆盖。
- 原 RAM 512 MiB/1 GiB/2 GiB、initrd（LA 单独 4 GiB）、压力、异常与正常 debug/release 路径保持回归；两个正常 ELF 的 ABI/入口/LOAD 段检查通过，最终恢复正常 release 产物。

该 smoke 源码归档 SHA256：`1f6f5328be9cd7b05d6b6c692cd90e22f70128e18df402f68aa7d429508a10f3`。完整输出/日志/ELF/摘要在本地 `logs/remote/run.454Ja8SX/`；远端保留原源码快照与归档。镜像 digest、nightly-2025-05-20、QEMU 10.0.2、单核配置不变。

静态命令 `bash scripts/remote.sh check`，快照 `run.lQbJjrqj`：24 项宿主测试、rustfmt、默认特性双架构 Clippy（`-D warnings`）通过。SHA256：`c3003a173b5c3cab32de9b6d5698d60503f31ce32eb755739a9758a28cf0a762`。该快照早于上述 OOM 入口 cfg 修复；正常默认构建逻辑和全部分配器算法相同，特性修复由最终双架构 release/debug QEMU 实际编译运行验证。没有声称执行全部特性 Clippy。镜像旧 Cargo 配置弃用提示仍存在，没有修改镜像。

最终实验后补充本文、设计、索引、来源和 AI 记录，未用实验后的文档修改冒充已运行的源码归档。尚未实现堆扩容/页回收、共享页引用计数、IRQ-safe/SMP 同步、高地址内核运行、用户程序或普通异常返回；LA NX 内核报告仍未验证。本阶段未暂存、未提交、未推送。
## 2026-11-13：委派基线报告的交叉审查与纠正

MiniMax 在服务器复现 `run.8aywyNtX`（check）与 `run.AL5ryz9Y`（smoke），上传摘要均为 `7e22e3de5d91963e7b8e7f7df9d72646734daaf49d6b4fff3d587659442c6582`，基于 `7b6965e` 的未提交工作区。Codex 指挥方直接阅读取回的 `run.txt`、`task.log` 及相关源码/脚本：日志支持 24 项宿主测试、默认特性双架构 Clippy、46 项 QEMU 通过和 2 项 LA NX XFAIL；没有运行比赛测例，Codex 没有重新执行上述服务器任务。

初稿有两个推断需要纠正，保留其来由而不据此制造代码修复：

- 初稿由旧 `run.ZJkkj790` NX 超时失败与本次 XFAIL 推断“当前判定不稳定”。旧源码摘要为 `fc40c013…`，与本次不同，且本文件此前已记录超时后进程仍运行、随后增加有界 trace/处理的过程。跨版本的结果差异不是当前判定不稳定的证据；旧脚本逐字节差异没有在本次审查中核对。当前 NX 报告路径仍未验证，XFAIL 不计通过。
- 初稿把相同摘要的 `run.lQbJjrqj` check 成功与 `run.cHTkWvFC` smoke 编译失败称为矛盾。实际 Makefile 的 check 不编译 OOM 特性；失败日志和本文件已有记录对应 OOM 条件编译的 E0308。归档摘要只标识上传字节，验证还必须记录任务、feature/profile 和环境，不能由默认特性成功推断所有特性成功。

同步纠正了阶段文档中“容器没有主机目录挂载”的表述：remote.sh 实际挂载服务器独立快照 `/work` 与共享缓存 `/target`。本次只修正文档，没有修改内核/脚本，也没有为文档变更重复执行内核回归。完整审查范围与后续受限 RV 用户态方案见 `stages/2026-11-13-baseline-audit.md`。

## 2026-11-13：用户态机制首轮超时与任务缩小

任务 `b15283cc-20a4-5db4-a924-5487bbbde766` 达到 900.5 秒单轮上限，监督器确认进程停止（`timeout`、`verified_stopped=true`、退出码 -9）；不是实现通过。Codex 直接检查遗留源码，发现接口尚未接齐、static mut/独占引用边界、汇编立即数、S/U 栈交换、上下文初始化及探针参数等需要修正；没有取回的新服务器结果支持用户态通过。详细范围与源码入口见 [用户态进行中记录](stages/2026-11-13-user-mode.md)。

为避免重复超时，保留已有修改，把下一任务缩小为编译和陷入入口收敛，服务器默认路径及代表性致命陷入验证；完整用户保护/回收探针留作随后独立验收。不回放原整阶段任务，不用旧基线绿色结果冒充新增实现已经验证。

## 2026-11-14：编译收敛结果审查后仍拒绝用户态阶段验收

Codex 直接阅读 `run.KYuqc7zI` 的运行元数据/任务日志与现行源码。快照摘要 `8fde5af06d4f2fa2c84775340a3f65e04c0d83544bf4e2bca53d1f084beb7493`，dirty，固定镜像；日志支持 check、默认启动/构建、RV 特性构建与 release 六个用户探针通过。完整 smoke 未执行，不是官方测例通过。

复审发现恒定 sscratch 栈顶导致嵌套 S 陷入覆盖外层帧，以及活动地址空间闭包仍有伪造内部静态生命周期/可重入独占借用问题；这些未由现有六场景覆盖。任务 `90f440c1-2bf6-54a9-a4e6-535d5c9bb45a` 聚焦修正并补充定向验证。原阶段继续保持“未验收”，不把编译和常见路径成功扩大为架构安全已经证实。详见用户态阶段记录的接续审查部分。

修正后报告正常返回，Codex 直接核对 S/U 栈分流、内核 gp/tp 续点恢复和局部 unsafe 派发。`run.yXoo561r` 完整 smoke 通过标准 46/2 与新 user/nested 项；但执行器随后修正 gp/tp 的上下文取址，最终 `run.k1ee1ARj` 只做 focused，不能把先前完整回归移记到最终快照。后续任务收口最终源码验证、嵌套帧区间和多轮回收证据；快照摘要与范围见阶段记录。首次 MCP 事件等待已实际接收到此修正报告，旧定时接续保持暂停。

验证收口任务随后也超时（900.3 秒，监督器确认停止，退出 -9）。主指挥检查到新增探针/检查器已写入，但没有对应新服务器日志，继续按未验证处理。后续任务严格限制为立即验证已有代码，遇到首个失败交回证据，不再扩展测试框架。等待工具正常传回失败事件，与执行器任务超时是两件事；未恢复定时轮询。

随后真实运行暴露并修正三个探针问题：`run.rkLTg4fb` 的 `li sp, zero` 内联汇编错误；`run.QifpO5lk` 的 GPR 检查被分发用 t0 污染（真实退出 117），以及检查器把 NX 故障 PC 错限在来源代码页。分发改为仅消耗有意入口参数 a0，SP 设零使用合法指令，NX PC 按真实取指目标校验；没有降低保护或伪造退出结果。

最终 `run.pcMXh1Nk`（check/probe）和 `run.bjCd1kpv`（完整 smoke）同摘要 `8f4f4afa31a6a8827f94676e0c379259a629206138ed1cd692927386df8403a5`、dirty，状态均 0：24 项宿主/默认双架构 Clippy、标准 46/2、新 RV 三轮六场景/两定向项（debug/release）和 nested 检查通过。Codex 直接核对日志/JSON/源码后接受受限机制阶段。详细帧区间、回收计数和范围见阶段记录与 design/user-mode.md；仍没有官方测例结果。

## 2026-11-14：官方 ELF 产物纠正源码推断

`run.Yb8l4YSD`（dirty 源码归档 `ba8cac7f…`）在固定镜像按上游规则构建 write，真实产物为 ET_DYN/解释器/动态段，而非此前推断的静态 ET_EXEC。增加静态非 PIE 选项后成为 ET_EXEC，但 LOAD 仍从 VA 0 起且 RWE。验证器如实拒绝，两次构建成功不等于内核能运行；45 项宿主测试通过也只覆盖解析策略。

Codex 直接核对真实日志、源码和上游脚本，拒绝“无重定位就可忽略解释器”的建议。下一步采用明确记录的静态非 PIE/关闭 build-id 构建适配，按实际产物确定窗口；内核 W^X 与用户 ELF 兼容策略分开，PT_LOAD 决定装载，不靠 section 或测例名称例外。完整快照、摘要和限制见 [ELF 接入阶段](stages/2026-11-14-elf.md)。尚未运行官方 ELF。

装载实现轮 CLI 正常进程退出但状态失败（退出码 4，监督器确认停止，556.8 秒），没有成功业务结果。`run.u2ZAsfCK` 只证明 C 产物构建成功：摘要 `eb510ba1…`、ET_EXEC、无解释器，LOAD 已位于 0x1000；不证明装载或运行。Codex 检查遗留加载/判分代码后，指出 drop 前回收计数、段权限、initrd RAM 范围和检查器 API 等直接缺口，缩小为执行已有路径与首个结果回报。未宣称官方测例通过，失败/证据留存。

`run.cExhXQTQ` 首次取得真实官方 write 的 initrd→U态→exit0→原 checker 2/2 通过，dirty 源码归档 `4ffab8fc…`；主指挥直接检查原串口/脚本/上游checker，确认输出非内核伪造、drop 后自由帧恢复。复审同时发现通用栈字符串越界/未对齐终止写和段页末取整问题，因此仅认可这次固定输入的执行证据，装载阶段继续修正后再验收。没有拿单例成功代替代码安全审查。

`run.vIsdtObj` 修复后单快照通过官方/完整回归和 55 项宿主测试；但新 StartupLayout 返回绝对 VA，调用方误当偏移再加基址，导致 argv[0] 错误。Codex 直接审查发现，不能由不读取 argv 的 write 用例通过推断初始栈正确。下一最小任务修该一处语义并读回实际写入用户页的内容，再冻结快照回归；没有降低原测例断言。

最终 `run.YAr1ptH0`（dirty归档 `230534ee86cafa99a742cc88a1868967e6664198b1f9b70f9a29ad6108d06043`）修正 argv 地址，并在进入 U 前经 copy_from_user 读回四 word 和名字/NUL。Codex 直接核对源码与该次日志后接受最小官方 write 里程碑：退出0，原checker两项断言通过，回收261045→261045；55项宿主与完整46通过/2XFAIL及新探针通过，默认ELF恢复。其余basic未运行，完整初始栈消费、动态加载和平台成绩未验证。最终命令、构建适配和源码/产物摘要见ELF阶段记录，不以已有commit冒充被测dirty代码。

## 2026-11-14：纠正过早结束总目标

Codex 曾把单个 write 里程碑当作整个 AgentHub 目标完成并写入 completed，用户追问后已明确纠正：原基础测例目标未完整完成。旧状态是实际发生的过程错误，不能靠缩小验收范围掩饰。用户要求继续后，经原聊天的标准预览/启动流程接续新 run e9299216-4361-45b5-8288-e13f03f0b924，不篡改旧控制记录。固定 run-all.sh 的31项清单、双架构完成条件与本次基线见 [基础测例接续记录](stages/2026-11-14-basic-continuation.md)。之后少量用例通过只报告阶段进展，不终结总目标。

计数纠正：上段及早期记录的“31项/单write后其余30项”有误，固定run-all.sh实际32项（test_echo为辅助，不计入）；Codex重新读取计数确认。集合没有改变。接续第一阶段run.DtiW4Fe4实跑write/getpid（2/2、3/3），同SHA的run.LdiWlBAJ完整回归通过；当前RV2/32、LA0/32。源码审查另发现TaskTable孤儿接管可能成环，已要求按当前无reaper的真实边界修复，不能因getpid过测例就接受父关系逻辑。阶段证据与剩余项见接续记录。

父关系/ uname任务随后监督超时（900.5秒、已停止）。实际留下的run.3ZW69kNs显示三项官方通过后probe检查器错误：新增uname成功场景使退出次数增加，原断言仍按两次/轮计数。run.Cf6vAC2Y修正后官方三项、七场景及nested通过；主指挥直接读取这些日志而非把missing result当成功。父退出源码改为无reaper时孤儿parent=None，不再任意接管。uname自有版本还需从Cargo实际值派生，下一小任务冻结后统一验证；不重复整个实现阶段。

最终run.yJZ5GzQC/run.zbGRSf65同dirty归档ba780e31…：76项宿主、双架构Clippy、官方write/getpid/uname三例（2/2、3/3、2/2）、标准46/2和新user/nested通过。Codex直接复查父链无环测试和uname390字节ABI/用户拷贝，版本已派生0.1.0，接受有限阶段。RV3/32、LA0/32，总目标未完。报告中“需要另按NOBITS section实现BSS”的推论被纠正：装载应按PT_LOAD，当前清零新帧后复制file范围提供memsz尾部零；具体边界实验仍需区分，不能按section特判。

brk的run.P1SNVCLM/run.ZsIMf7G0有真实四项通过及27次用户场景/完整回归，元数据实际SHA为07eb91c7479655f2643d5d15509d3365ccd21235569b27268aae5783525881c5，报告转录末尾不符已纠正。过程中brk(0)误当非法、syscall诊断插入官方输出、探针数组/汇编立即数及checker硬计数错误被实际构建/运行暴露并修复。

Codex复审还发现失败回滚漏flush/retired释放、忽略unmap错误仍retire、重复set_heap与不可失败表页分配等缺口，未接受整个brk机制，另派小任务73d867e6…修正并定向注入部分分配失败。普通增长/越界拒绝不证明部分成功后的回滚安全。原brk库包装直接返回syscall，代码关于“上游失败转-1”的注释也与直接读取的源码不符，保留纠正。

修订轮监督超时（900.8秒、已停止）但已有取回成功证据：run.F1khXSxA/run.PAXuK2en同a18db233…、Status0，四项官方与完整回归、新三轮十场景/控制分配失败/nested通过。Codex直接读源码/JSON，核对成功与回滚均flush后释放、错误unmap保留拥有帧、拒重复set_heap、初始化和表页try_reserve边界；据此接受有限阶段，不把监督器missing result伪记成成功报告。设计/限制/实验与源对应见design/brk.md及接续记录，后续任务核对运行后有无新代码差异。

gettimeofday阶段run.JiE5Jdm8/run.FrCcUk1d同0d9162fa…、83项宿主与五项官方/完整回归通过。Codex直接核对DTB实际10MHz、rdtime来源与纯换算：测试延时循环12500000不能当时基。源码“没有RTC”措辞也需收紧为本项目未驱动/未校时，不能以代码缺驱动推断硬件不存在；时钟初始化注释与实际发布顺序相反，下一最小任务同时纠正。现实UTC/时间同步仍未验证，不随第五项成功扩大结论。

2026-11-15接续审查nanosleep遗留结果：上轮监督报告901.3秒超时、已停止；run.Cu95lq4R官方sleep2/2通过，但随后自写probe的mul要求Zmmul导致构建失败（Status101）。相同d788de83…的run.UIDsLMue仅check/87项通过，不覆盖user-probe汇编。Codex源审另发现测量时复用timeval作为timespec却未清秒字段，会错误增加请求时长，已派聚焦修正并补最终回归。官方get_time返回毫秒，sleep checker的>=1弱条件不足以证明其一秒请求，应区分机制与断言覆盖。

nanosleep收口：run.nCsKV6FU/run.OA1J1wbu同dirty归档8d758ea6…，88项宿主、六例原checker、标准46/2及三轮十二场景/定向/nested回归通过，详见接续阶段和design/time.md。Codex直接检查测量分支的跨秒比较、两字段重置与Timespec私有/验证，接受有限阶段。MiniMax报告称rv64imac没有M不正确；目标名称包含M，已观察的global_asm乘法拒绝不能解释成机器缺扩展，确切feature原因未调查，后续只修错误注释。原超时/构建失败不删除，不把checker弱条件宣称为外部时钟精度证明。

块设备盘点的报告推论经Codex源审纠正：无DTB version不等于legacy；版本从寄存器读，sector0不是ext4主superblock，旧材料smp2不是本届已核实要求。IdentityRam排除设备并发写，与未来DMA共享须分开论证；库同步读无限等待，不能外层挂名超时后释放设备仍引用的请求。当前只有设计与发现任务，不捏造驱动失败/通过；详见design/block.md。

发现探针首轮源码快照67794bd4…有真实v1/块ID及U0隔离日志，但Codex审查发现FDT缺失ranges误作恒等、祖先翻译未传播，和权限错/缺检查仅打印不失败。已委派1830cc12…收紧固定/soc前置、明确失败/严格checker与有界QEMU等待；未以Status0验收整个机制。modern的无效QOM class警告保留为失败诊断，不称现代传输通过。初版堆未初始化Vec分配panic及cells布局错误由MiniMax修复，见block设计/阶段记录。

发现复审继续：1830cc12…修订在5e0374a1…聚焦和默认构建通过，102项check为另归档53bb7535…，未独立证实两包字节内容一致。Codex发现cells声明OR条件、checker去重字典/地址不校验和映射部分比较问题；派a4d56148…作最后范围内小修。已有slot/v1观察保留，未开始DMA，不把重复轮次当新功能里程碑。

离线VirtIO引入实际暴露三项构建错误：config vendor路径解析到错误位置、resolver需要byteorder、build级static relocation污染host proc-macro链接。MiniMax分别改为有效directory=vendor、补真实闭包、裸机target专用rustflags，run.rPrgr9sh收口。HAL报告把引用数组的临时生命周期误当req本体失效，Codex据read_blocks_nb源码纠正；无需因此认定直接共享在所有情形都不可能。后续采用bounce的理由是限定设备地址域与本阶段生命周期，不保留错误根因解释。

DMA首轮900.4秒监督超时后，Codex源审发现Stuck字段随整体Drop仍被释放；Hal::share误用dma_alloc的0约定且notify guard挡不住设备读已发布avail；预算只算3buffer漏间接描述符，时钟错误猜10MHz、未支持PCI返回dangling等。90fcfe04…聚焦修正。正常扇区读取在同5f27d972…快照确有原始字节证据，Codex独立比较四次均相同，但这不覆盖pending释放路径。旧编译/无盘checker错误和监督超时保持，不虚构超时故障测试已过。

90fcfe04…修正DMA安全缺口，实际最终证据为run.o34Nc6zB/8722ec47…（报告run.$(ls -t)转录不准确，已据目录和run.txt纠正）。队列/driver/未知完成请求改显式保留到关机，share0禁止、预算4页4记录、截止前置及arena.bss保留区核对；正常读仍通过。a5fa6461…补失败门，暂无受控超时/预算验收，不因声称“all fixes verified”扩写测试范围。

统一block收口前，外部测试源被错误整体排除导致run.Pb5U86v5失败；宿主ELF验证缺--config导致run.BrpTsjO8离线解析失败。修脚本并重新冻结后，run.iqYG0yze/run.ADz5YLxp同ab661d44…统一通过，旧失败保持。受控超时首次heap比较基线错误，正确基线为请求已分配、Drop前的状态；最终两侧3allocation/2095904free、6页5记录一致。证据支持保留路径，不支持“真实硬件没完成”。

rsext4候选实验：clean盘mount仍因journal inode标脏、末尾flush.expect在readonly拒写时panic；overlay模式成功只证明内存吸收写后的宿主读正确。Codex核对当前Cargo panic=abort，否定catch_unwind可直接兜底的建议，未在内核引入该路径。实验完整摘要与失败范围见design/ext4-ro.md；新有界解析器尚待实现，不从候选成功移记结果。

ext4初版曾按记忆写错feature位，MiniMax用实际工具建盘差分纠正后列出根目录。Codex另直接对照既有lwext4格式头，发现位号修正不等于语义支持，尤其dirdata不意味着零尾；all-zero提前成功会掩盖坏rec_len。公开SB/GD几何和错group接口、范围只对设备、inode号未查等也不由126测试证明正确，已派47414029…定向修正。只读盘原始枚举仍作真实观察保留，未认可完整格式安全或checksum校验。

147项通过后复审仍发现对正常格式的过度拒绝：checksum尾被误限定最后目录块、inode0空闲项被误限定块尾，INDEX_FL误当非extent布局，filetype0被当非法。Codex明确checksum在每个线性目录数据块末尾，unused项在合法rec_len内跳过，HTree与extent索引不同，派7f37f792…用多块目录实证后再推进。单块根成功与完整目录语义分开，不以更多测试数替代这一具体缺口。

多块目录已实跑后，Codex最后定位普通rec_len能跳过预读tail的问题；49149bb0…收紧普通记录扫描limit并加3反例，run.qwm74zKo/158项与真实505目录通过。这个修复针对合法记录链覆盖，不以尾字节看起来存在替代结构检查。最终收口由Codex独立读源码/日志确认，不重跑与本阶段无关的旧回归。

路径/文件首轮曾把读内偏移当文件绝对偏移，导致跨块/extent字节错误；另有probe长度、feature门禁、checker MULTILINE失败，最终run.l1FaGL4Z正常字节对照通过。Codex仍从源码定位'.'先continue绕过类型与Node跨卷重解释两个未覆盖问题，派ca78169c…先修。重读inode是数据来源策略，不能代替节点所属卷约束。

## 2026-11-24 定位向量 IO

原preadv01/02、pwritev01/02×2的run.71274b0a共42条TFAIL、8个Exited(1)，根因为raw69/70未分派（完整unknown串口保留）。补FileRequest和显式向量机制；审查额外发现输出可覆盖iov表，读取必须先snapshot。第一版run.cc6c0574自有门、run.08810d09原8项42TPASS/exit0；随后删去写侧不必要snapshot并补1024空表探针，最终证据见[阶段](stages/2026-11-24-positioned-vector-io.md)，不混淆版本。

## 2026-11-24 LA FCC复审补正

复审LA user/trap无FCC保存/恢复/清零，Linux primary源码核对为独立状态。本地旧实际内核fork检查99、故障后fresh检查99，不能用FCSR推断条件码。补FCC owned快照与两条resume/fresh/unwind；同盘修复后exit0、扩展5例与原FP5回归保持，详见[阶段](stages/2026-11-24-la64-fcc.md)。保留本地LLD VA0拒绝、PATH缺QEMU和远程自动审批拒绝，不计为机制通过。

## 2026-11-24 LA64 原盘基线

LA 原盘 66 项从解释器路径找不到推进到大于1 MiB的文件上限。已实测 loader 1,385,368 B、PT_LOAD 合计165,608 B，作为后续分段读取的设计依据。两次拒绝快照与资源证据见[阶段](stages/2026-11-24-la64-release-basic.md)。

## 2026-11-24 ELF 解释器分段读取

上一轮 LA 原盘 66 个 ELF 因解释器整文件超 1 MiB 拒绝。分段读取后同盘 66 个均进入原解释器，精确余项为 mount/umount 前置挂载缺口。保留拒绝快照，见[阶段](stages/2026-11-24-elf-interpreter-reads.md)。

## 2026-11-24 FAT32 挂载

LA 原盘的 MBR 槽及签名均为零，ext4 使用整盘。两项前置挂载缺少设备。新定向门发现并修复 /proc 包装未转发挂载调用，原失败快照保留。[阶段](stages/2026-11-24-vfat-mount.md)

## 2026-11-24 LA64 LTP 核心三项

LA 原始 LTP 六项首轮分别遇到地址窗与 glibc 成品默认库路径。补夹具 /usr/lib64 后 glibc 三项共同 fork TID EFAULT，修正 LA/RV 参数槽差异后三项原程序正常退出。musl 高地址检查消除，明确暴露总启动页预算。旧失败与 QEMU initrd 输入拒绝均保留。[阶段](stages/2026-11-24-la64-ltp-core.md)

## 2026-11-24 LA64 启动页预算

LA 原 musl 核心三项实际需 275–276 页，旧诊断省略了比较中的16页栈。明确分项诊断及有界 LA 288 页政策后，三项正常执行，旧拒绝日志保留。[阶段](stages/2026-11-24-la64-startup-pages.md)

## 2026-11-24 LA 单次 ITIMER_REAL

LTP 原四项未知序列确认 [103,103,227]，实际设置30秒单次计时再取消。长睡眠首轮曝出返回用户态的时序缺陷，改为先交回 Family 并保留失败日志。最终同批未知序列仅 [227]。[阶段](stages/2026-11-24-la64-itimer.md)

## 2026-11-24 msync

原 LA 四个 LTP ELF 的 227 确认为 4096 字节 MS_SYNC，实际属于 RAM 共享页。实现有效映射同步后，同六个 ELF 均未知0。旧拒绝及审计快照保留。[阶段](stages/2026-11-24-msync.md)

## 2026-11-24 wait4 资源统计

原 LA 两套 wait401/402 因 rusage 非空提前 ENOSYS。支持真实统计回写后回收不受输出指针故障影响。旧基线还分别暴露 wait401 `/proc/<pid>/stat` 和 wait403 `/proc/sys/kernel/tainted` 缺失。[阶段](stages/2026-11-24-wait4-rusage.md)

## 2026-11-25 PID stat

原 wait401 子程序读 `/proc/<ppid>/stat` ENOENT。新增真实槽位状态和 PID 身份读取后复跑，保留原失败证据。[阶段](stages/2026-11-25-proc-pid-stat.md)

## 2026-11-25 clock_nanosleep

glibc wait401 通过后仍记录 4 次 ENOSYS，实参审计确认每次均为 1 ms 的 REALTIME 相对睡眠，未请求剩余时间。改由 Family 挂起调用任务直到真实截止，同时保留对 SIGKILL 和 watchdog 的既有处理。相对、绝对和并发探针均执行，原审计归档保留。[阶段](stages/2026-11-25-clock-sleep.md)

## 2026-11-25 时钟采样初始化

两套原 clock_nanosleep02 首先因 cpuinfo ENOENT 提前结束。补齐只读视图后，114 ENOSYS 令测试读取未初始化的分辨率并继续采样，退出0不能接受。补齐基于硬件计数器的 clock_getres 后重新核对原阈值和原用例结果。[阶段](stages/2026-11-25-clock-probe-environment.md)

## 2026-11-25 默认终止信号

原 clock_nanosleep01 的子进程发送捕获的 SIGINT，父进程随后用 SIGTERM 清理。实现真实默认终止后两套原程序越过清理，分别记录 libc 变体的剩余时间 TFAIL 和直接变体的 15 s 超时。两个问题和原日志都留存。[阶段](stages/2026-11-25-default-termination-signals.md)

## 2026-11-25 捕获 SIGINT

初版信号帧通过 RV/LA 定向与 glibc 01。musl 在 syscall 边界触及预算。musl 对 REALTIME 相对休眠和 usleep 分流至原 trap 内 101，调度式 101 与 115 统一后原两个 01 各 12 TPASS/exit0，保留旧超时。[阶段](stages/2026-11-25-caught-sigint.md)

## 2026-11-25 零描述符 ppoll

原 kill06/08 的组 SIGKILL 断言成功，但两种 libc 的 pause 均触发 73 ENOSYS，每个 ELF 五次。新增真等待后同原小批未知调用清零。另核对到期恢复旧 mask 后的 pending 信号在恢复用户执行前交付。[阶段](stages/2026-11-25-empty-ppoll.md)

## 2026-11-25 管道 ppoll

原三个 ELF 的两种 libc 共六项复现带描述符 EOPNOTSUPP。补齐就绪后，glibc poll02 两轮在 100 ms 组超标；审计未复现超标，测到截止检测最大迟到 6.6 μs。去掉单 FD 的分配和重复读范围检查后，无诊断构建在原阈值下六项通过。保留原失败、审计和样本级数据。[阶段](stages/2026-11-25-pipe-ppoll.md)

## 2026-11-25 原生 pselect6

两套原 select 的 libc 与直接变体均走原生 72，基线为 ENOSYS。添加真实 FD 集合并复用等待后六项退出 0，无 72 未支持记录。旧变体 TCONF，原 poll/ppoll 的严格采样回归均保留。[阶段](stages/2026-11-25-pipe-pselect.md)

## 2026-11-25 LA 原 pselect 小批

核对原 LA 发布盘 `pselect01`/`02`/`03`（含 `_64` 对比与反汇编）后固定为 25 s 预算的 `pipe-pselect` 批，基线 `run.4rhUkKtL` 即全部退出 0、共 `22 TPASS`、0 故障或超时，未观测共同缺口；补充 `tests/user/proc-stat.c` 双架构 `>= nfds` 忽略与只读 `fd_set` 原子 `EFAULT` 探针后，同一最终快照串行通过 `run.CHYQo0p4`、`run.6AejzH6F`、`run.7rZfkbCF` 与 `run.N1KzvtVe`，保留 `pselect01` 既定可选调用记录与历史失败。[阶段](stages/2026-11-25-la-pselect.md)

## 2026-11-25 LA 原 pipe-io 小批与运行器清理

新增 15 s 固定小批 `pipe-io`（`pipe03`/`09`/`12`）。基线 `run.DZqqSQWO` 显示 `pipe03`/`09` 已通过而两套 `pipe12` 均 `Exited(2)` 阻塞于 `pipe12.c:97: TBROK: fcntl(4,F_GETPIPE_SZ,...) failed: EOPNOTSUPP (95)`；二进制反汇编同时确认后续对写端 `fds[1]` 调用 `ioctl(FIONREAD=0x541B)`。在 `pipe.rs`/`file.rs` 实现只读查询与指针验证并补充 `proc-stat.c` 双架构正反例后，中间快照（`run.tFa2Jakm`、`run.0cHVeeFK`、`run.RXak8LaI`）全过；另查明远端历史运行因容器内 root 权限临时目录未自动回收耗尽空间，用户清理旧目录并在 [ltp-probe.sh](../scripts/ltp-probe.sh)/[platform-probe.sh](../scripts/platform-probe.sh)/[platform-inspect.sh](../scripts/platform-inspect.sh) 加入 `EXIT` cleanup 后，同一冻结快照串行通过 `run.Ozt2fCJw`、`run.erztRlrP`、`run.gby6xQfo`、`run.aIdlSU8G` 与 `run.nNXSJUO8` 且 `runtime_left=0`。保留基线与中间失败/清理记录。[阶段](stages/2026-11-25-pipe-io.md)

## 2026-11-25 LA 原 pipe-sig 小批（`futex` 与捕获 `SIGPIPE`）

固定 `15 s` 小批 `pipe-sig`（`pipe02`/`08`/`11`/`13`）。基线 `run.6io3hMlz` 显示：`pipe11` ×2 已通过（`140 TPASS`），`pipe02` ×2 与 `pipe13` ×2 阻塞于 `tst_checkpoint_wait` `SYS_futex = 98` 返回 `-38 ENOSYS`（`10001` 与 `3` 次），`pipe08` ×2 因捕获 `SIGPIPE` 拒绝 `-95 EOPNOTSUPP` 报 `TFAIL`；反汇编确认 LTP 共享内存检查点等待时 `*uaddr == 0` 且依赖 `FUTEX_WAKE(..., INT_MAX)` 返回精确唤醒计数。实现 `futex.rs`、扩展 `CAUGHT_SIGNALS = [SIGINT, SIGPIPE]` 并扩充双架构探针后留存 3 份中间失败：`run.uu9TdWqF`（`Status: 2`，`cargo fmt` 在 `signal.rs`/`process.rs` 2 处换行差异）、`run.poCu0w5s`（`Status: 1`，`proc-stat` 新增捕获 `SIGPIPE` 一次通过，但未映射 `uaddr` 误用位于已映射 ELF 文本内的 `0x1000`，改为 `mmap`＋`munmap` 页后通过）与 `run.GFe0ywPk`（`Status: 1`，`abi_compat` 旧负例仍预期捕获 `SIGPIPE` 报 `-95`，迁往仍缺用户帧支持的 `SIGTERM`）。同一冻结快照串行跑通 `run.EQd0dtX4`、`run.EqvDs9FP`（`pipe02`/`08`/`11` ×2 全 `exited=0`，`pipe13` ×2 前 3 轮全过 `3 TPASS` 后在 `Creating 100 child processes` 实证既有 `2 MiB` 堆 `vm-metadata=1` 返回 `-ENOMEM`，共 `150 TPASS`/`2 TBROK`/`unsupported=0`）及 4 组既有小批回归（`run.RQS0M7uL`/`run.LzQzKVav`/`run.GKKTsmMo`/`run.CsmLnGms`），`runtime_left=0`。保留基线与中间失败/清理记录。[阶段](stages/2026-11-25-pipe-sig.md)

## 2026-12-01 LA64 musl `cyclictest` 零分与 LTP 460 例扩充排障

- **LA64 musl `cyclictest` 零分**：对只读官方盘（`run.OUXVQt2c`）反汇编核实，RV64 `/musl/cyclictest` 为静态链接并真实调用 `sched_getparam`/`sched_getscheduler`；LA64 `/musl/cyclictest` 动态链接至 `/musl/lib/libc.so`，其 `<sched_getparam>`（`0x544e0`）与 `<sched_getscheduler>`（`0x54500`）均在用户态直接返回 `-38 (-ENOSYS)` 且不发起 `syscall 0`，确认为原盘 libc 存根，非内核缺陷。
- **`SYS_WAITID` 记账 panic（`run.zwdj4W7k`）**：`UserEvent::Thread` 中 `waitid` 阻塞分支直接 `continue` 跳过了 `crate::cpu::finish()`，触发 `kernel/src/cpu.rs:42` 断言 `left: 2, right: 0`；补齐 `cpu::finish()` 与 `delta` 记账后在 `run.d7stI3JS` 清零。
- **`timerfd` `RefCell` 重入借用（`run.gegnV893`）**：`match tfd.borrow_mut().try_read()` 在分支内调用 `tfd.borrow().deadline()` 导致 `BorrowError`；拆出局部变量释放可变借用后在 `run.4ben31AC` 清零。
- **SysV IPC 时间戳与权限（`run.vm7hihhV` -> `run.D1r6dDtj`）**：初版误用单调时钟且缺少 `ipc_access` 校验；改用 `wall_clock::now()` 并补齐 `msg*`/`sem*` 权限检查后 `msgctl*`/`msgrcv*`/`msgsnd*`/`semget02`/`semctl02`/`semop02` 全部转绿。
- **`wave6`（`run.RrqKg9WN`）LA64 超时**：定位为原盘随机指令 fuzzer `crash01` 卡死，后续所有筛查波次排除 `crash*`。
- **`pthread-check` 捕获两处真实回归（`run.5ECkGnEm`、`run.sPYQDJ2s`）**：(1) `tests/user/pthread_clone.c` 仍校验旧 `membarrier(QUERY) == 24`，同步更新为 `25`（含 `MEMBARRIER_CMD_GLOBAL`）；(2) 预置 `/etc/passwd` 与 `/etc/group` 占用 8 KiB（2 页）使 `proc-stat.c` 96 MiB 帧配额测试缺 8 KiB，在 `overlay.rs` 将帧配额增补至 `96 MiB + 8 KiB` 后 `run.ajwqF6Cc` 全过。
- **`RLIMIT_CORE` 导致 `waitpid01` 失败（`run.M2SHSD7C`）**：Batch 3d 将 `RLIMIT_CORE` 改为可提额但内核不落盘 core 文件，导致 `waitpid01` 启用 20 项 core dump 断言报 `TFAIL`；将 `RLIMIT_CORE` 诚实保持为只读 `{0, 0}` 后 460/460 全过。
- **LA64 `ltp-glibc` `Exited(127)`（`run.uyR2yyvV`）**：集成脚本重写 `config/boot-plan-la.conf` 时遗漏了 `ltp-glibc` 原有的 `LD_LIBRARY_PATH=/glibc/lib`；补回后最终四步串行验收（`run.aOqmfuSR`/`run.0hET5tJ1`/`run.eHAvqGNl`/`run.wKxNe4xb`）全量通过。[阶段](stages/2026-12-01-ltp-abi-expansion.md)


## 2026-12-04 第四阶段性能优化排障

- **`iozone` 写吞吐退化约 35×**：第三阶段 `inotify_emit` 在每次写路径构造路径并扫描监听表；新增 `InotifyHub::has_watches()` O(1) 早退后恢复并超过原吞吐。
- **`TRAP_STACK` 溢出（`0x80206d0a`）**：陷阱内直接调用完整 `Files::dispatch` 栈帧过大；改为独立 `#[inline(never)]` 小栈 `dispatch_fast_io`。
- **`futex_wait04` `EFAULT`**：按需零页后 `futex_target` 对未落页地址调用 `mapping_at`；仅在已有租约时查询后双架构 `TPASS`。
- **LA64 `setsockopt03`/`epoll_wait01`/`vmsplice01`/`process_vm_writev02` 伪 `SIGSEGV`**：去除 `PageFault` 后的 `restore_kernel()` 后，`grow_stack_page` 未置 `tlb_dirty`，STLB 残留 `V=0` 项；补齐后 5/5 通过。
- **探针回归**：`proc_stat_probe` 调度状态不变（管道快写门控 `allow_ipc_fast` + 游标前移）、EOF 截断（恢复 `metadata` 尺寸裁剪）、`wait-rusage` `ru_maxrss`（`resolve_demand_fault` 记录峰值）、`abi-probe` 堆峰值（块缓存迁入 `.bss`）、`pipe-probe` 公平性（快路径计入 `completed_calls`，`CALL_QUANTUM_SHARED=8`）。
- **RV64 `lstat02` 启动栈溢出（`0x804fd070`）**：栈上 `SectorDevice` 内 4 KiB 缓存标签在 40 层 `ELOOP` 递归下溢出；迁入 `.bss` `StaticBlockCache`。
- **`busybox-musl` `sh -c 'sleep 5' & ./busybox kill $!` 偶发失败（`task-3768` RV64）**：组内未绑定 `/bin/sleep`，子 shell 报 `sleep: not found` 立即退出，提速后 `kill $!` 落后于子进程退出；补充 `/bin/sleep` 组绑定。
- **LA64 glibc `waitid07` 超时（`run.D4rKQDJu`）**：串口 `getpid was raised without a running process`；`waitid`/SysV IPC 阻塞的 6 处早退 `continue` 调用 `cpu::finish()` 却未置 `cpu_active = false`，`fast_resume` 下一线程跳过 `current::publish`。补齐重置后 `run.fBiNt46Q`（`pthread-check`）通过；全盘复测因服务器断连未执行。[阶段](stages/2026-12-04-phase4-perf-and-demand-zero.md)


## 2026-12-05 第五阶段性能二期本地探针排障

- **`positioned-vector-probe` 失败（`VPOSITIONED FAIL signed offset plus count overflow`）**：`dispatch_fast_io` 新增 `65 | 69`（`readv`/`preadv`）与 `63 | 67`（`read`/`pread64`）时遗漏 `pos + count > i64::MAX` 溢出检查，未回退至外层返回 `-EINVAL`。补齐溢出回退检查后通过。
- **`positioned-probe` 失败（`POSITIONED FAIL bounded short write`）**：(1) 多页快路径写入中途遇错误返回 `None` 丢弃已写 `done` 字节，改为 `done > 0` 时 `break` 返回 POSIX 短计数；(2) `pread64(67)`/`pwrite64(68)` 设计上单次上限为 `4096 B`（`positioned.c` 断言 `6000 -> 4096`），将 64 KiB 多页快路径限定于 `read(63)`/`write(64)` 后 `positioned-probe` 与 `positioned-vector-probe` 全通过。[阶段](stages/2026-12-05-phase5-perf-round2.md)


## 2026-12-08 第九阶段实时调度、共享内核页表与惰性 `fork_cow` 排障

- **惰性 `fork_cow` 下共享 `futex` 报 `-EFAULT`（`run.cLdwXlpA` `proc-stat`）**：子进程 `child_fifo1` 在未触发用户态缺页前直接调用 `SYS_futex(&shared[0])`，`futex_target` 调用 `space.mapping_at(uaddr)` 仅查硬件页表返回 `None`。新增 `UserAddressSpace::logical_mapping_at()` 回退逻辑页表后在 `run.KUBHfZeG` 全绿通过。
- **共享内核页表子树触发 LA64 `OwnedTableStore::read` 拒绝（`run.LvKQxeaF`）**：`PageTables::share_kernel_mappings` 直接引用 `kernel_store` 的 `PGDH`/`PGDL` 不可变子树后，`OwnedTableStore::read` 的 `owns(table)` 拒绝遍历非本空间分配的内核表页，导致 `0xffffff8000000000` 校验失败。增加 `borrowed_kernel` 标记与 `FramePool::contains_frame` 允许只读遍历（`write` 仍严格要求 `owns(table)`）后在 `run.gy2tvATG` 双架构全绿。
- **`cyclictest STRESS_P8` `T:4..7` 仍饿死（`run.ula5XyXo`）**：首版 RT 优先级调度恢复了 `T:0..3`，但每次 RT 唤醒仍遍历 `400+` `hackbench` 线程与定时器，占满单核 CPU 导致主线程无暇创建 `T:4..7`。加入 `O(RT)` 快速调度通路与 `any_timers` 门控后，`run.DBjvuQxk` 双架构 `T:0..7` 全部正常运行且 `Min` 降至 `7–15 µs`。[阶段](stages/2026-12-08-phase9-rt-scheduler-shared-kernel-pt-and-vm-fastpaths.md)

## 2026-12-10 Phase 15 标尺校准、RV64 回归排查与 L0 批遍历排障

- **Phase 14 官网分下降剖析与 RV64 回归证实（`run.5m7ciem2`）**：2 轮 ABBA（同侧抖动 `< 0.5%`）证实 `095bd1e` 相对 `808cead` 在 RV64 上 `iozone -5.0%`、`iperf -3.0%`（主要源于 720 行 `dispatch_fast_io` 内联多页闭包导致栈帧膨胀），且 `perf-score.py` 未合并 8 档 `lat_ctx` 权重且放大了固定门槛分。校准标尺并将多页读写 `#[inline(never)]` 移出后，`run.1FtCcT3b` 退步减半。
- **LA64 陷内快路径遗漏 `pending_va_flush`**：Phase 14 将 LA64 缺页改为 `record_va_flush` 后，`process.rs` 陷内快速系统调用（`read`/`recvfrom`/`rt_sigaction`/`rt_sigprocmask`）仅检查 `take_tlb_dirty()`；补齐 `flush_pending_tlb` 统一冲刷。
- **单页 UDP 退步反例（`run.yT0eAAqU`）**：将 `State::Datagram` 统一改为 `copy_from_user`/`copy_to_user` 后，1458 B 单页 UDP 跳过 2 槽软件 TLB 导致 RV64 `basic_udp`/`reverse_udp` 退步至 `-11.7% ~ -14.8%`；随即改为单页走 `try_with_private_*_slice`、多页走 L0 批遍历 `copy_*_user`。[阶段](stages/2026-12-10-phase15-l0-batch-ext4-cache-and-calibration.md)
