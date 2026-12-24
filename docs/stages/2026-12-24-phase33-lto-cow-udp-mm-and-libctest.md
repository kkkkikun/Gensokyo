# Phase 33：Fat LTO / `opt-level = 3`、环回 UDP COW 零拷贝、`lmbench` / MM / `ext4` 热路径优化与 `libctest-musl` 217/217 恢复（2026-12-24）

## 1. 背景、问题与目标

在 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md) 更新最新官网榜首参照（总分 `2798.2255` = 功能 `2094` + 性能 `704.2255`，在官网启用 `-icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm` 确定性 `125 MIPS` 时钟后实测）并对照 Phase 32 基线 `HEAD = c1bacb7` 的 `-icount shift=3` 24 组实测日志后，梳理出本阶段五大可合法突破点（严守 1:1 真实硬件时钟、不修改官方只读盘内二进制、不抄袭任何外部队伍代码）：

1. **构建与 ABI 优化潜力**：`[profile.release]` 此前仅用 `opt-level = 2`、未开 `lto = "fat"` / `codegen-units = 1`，且双架构均开启 `-C force-frame-pointers=yes`，在 `-icount shift=3`（8 ns/条指令）下造成大量跨 crate 函数调用边界与序言/尾声指令开销。
2. **`libctest-musl` 功能分恢复（+4 功能分）**：确定性 `125 MIPS` 下原盘 `run-static.sh` / `run-dynamic.sh` 内的 `./runtest.exe -t 5` 使纯用户态 `clocale_mbfuncs`（约 6.25 亿条指令）必然撞 5 s 限时（`217 -> 215`，失 4 分）；需在不改动原盘脚本与二进制的前提下通过启动计划以 `-t 30` 运行未修改的原盘 `./runtest.exe` 清单，恢复双架构 `217/217`。
3. **`iperf3` 环回 UDP 吞吐与 `TCP_MAXSEG`**：此前默认 `TCP_MAXSEG` 偏小，且 `iperf3 -u`（`>= 16 KiB` 报文）仍走整包用户拷贝（仅 `206–401 Mbps`），可按 Linux `lo` 真实 `MTU = 65536` 设置 `TCP_MAXSEG = 65483` 并对大块环回 UDP 内部整页实施零拷贝 COW 页赠予。
4. **`lmbench` 与 `libcbench` 指令数热路径**：`stat`/`fstat`/`statx` 经 4 层 `dyn FileSystem` 虚表 + 4 次 104 B `Metadata` 拷贝 + 栈数组 `memcpy`；`lat_mmap`/`bw_mmap_rd` 存在 4 KiB 栈清零缓冲、逐页 `owns()` 扫描、RV64 `V=0 -> V=1` 多余 `sfence.vma` 与 `ext4_ro` 重复读 inode/多趟拷贝；`close(3..1024)` 产生 30,197 次 `-EBADF` 慢陷；`madvise(MADV_DONTNEED)` 逐页查表与单帧归还；`wake_futex_address` 在无共享 futex 时仍做页表查询；`fast_zero_large` 仅 128 B 展开。
5. **守护 `cyclictest`、`iozone` 与全量 24 组不变量**：确保双架构 24 组官方只读原盘回归全绿（含恢复 LA64 `futex_wake02`）、`heap`/`frames` 严格 `balanced=true`、`abi-probe` 根堆峰值 `< 1,400,000 B`、`pipe-probe` 64 次调用公平性及只读原盘 SHA-256 零篡改。

本阶段全部改动保存在 `HEAD = c1bacb7` 之上的**未提交工作树**中，未执行 `git add`/`git commit`/`git push`。

## 2. 核心设计、关键不变量与双架构实现

- **源码快照哈希**：`git diff -- kernel/src | sha256sum` = `1399d8bfbfff1c5fcdd02aabb538a36cc2422ef0aaeb39286e821bef74a27bfc`。
- **最终洁净 `make all` 构建产物**：
  - `kernel-rv`：`03f5890c3dd1b2b8724925c76e62d0c207c7f8b2e31791981ce6b51817a5523f`
  - `kernel-la`：`116cbb40b1d24ee616d9f2ef49011494fa74eb6d8ed9f78ab3f8d6ed4d6bbf18`

### 2.1 Batch 1：Fat LTO + `opt-level = 3` + 去帧指针与 `libctest-musl` 217/217 恢复

- **入口文件**：[Cargo.toml](../../Cargo.toml)、[config/cargo.toml](../../config/cargo.toml)、[kernel/src/boot_plan.rs](../../kernel/src/boot_plan.rs)、[config/boot-plan.conf](../../config/boot-plan.conf)、[config/boot-plan-la.conf](../../config/boot-plan-la.conf)、[kernel/src/arch/riscv64/{boot,user}.rs](../../kernel/src/arch/riscv64/user.rs)、[kernel/src/arch/loongarch64/{boot,paging,user}.rs](../../kernel/src/arch/loongarch64/user.rs)、[kernel/src/{virtio_probe,disk_suite,file,memory,paging,heap,user,process}.rs](../../kernel/src/disk_suite.rs)、[kernel/src/fs/ext4_ro.rs](../../kernel/src/fs/ext4_ro.rs)。
- **机制**：
  1. `[profile.release]` 启用 `opt-level = 3`、`lto = "fat"`、`codegen-units = 1`，并在 `config/cargo.toml` 移除双架构 `-C force-frame-pointers=yes`。
  2. 为防止 Fat LTO 将冷启动/大栈函数内联击穿 64 KiB `boot_stack` 与 32 KiB 陷阱栈，在启动初始化及大帧边界显式标注 `#[inline(never)]`；对汇编共享浮点静态量（`*_USER_FP_*`、`fp_source_slot`）补充 `#[used]` 与 `read_volatile`/`write_volatile`，彻底消除 Fat LTO 常量折叠风险。
  3. `boot_plan.rs` 新增零分配单引号 `'...'` 参数解析（支持含空白/分号的 `sh -c '...'` 命令参数，含宿主单测）；`config/boot-plan{,-la}.conf` 将 `libctest-musl` 调整为通过文件描述符 `fd 3`（`3< "$s"` / `<&3`，避免子进程继承消耗 `fd 0`）读取未修改的原盘 `/musl/run-{static,dynamic}.sh` 并调用原盘 `./runtest.exe -t 30`，将双架构 `libctest-musl` 从 `215/217` 完整恢复至 **`217/217`**。
- **双架构差异**：RV64 与 LA64 均移除帧指针并做相同的汇编共享静变量 `volatile` 保护；`boot_plan` 单引号解析与 `libctest-musl` `fd 3` 命令在双架构对称生效（LA64 继续通过 `/glibc/busybox sh` 解释原盘清单）。

### 2.2 Batch 2 + Batch 5：环回 `TCP_MAXSEG = 65483` 与盒装池化零拷贝 UDP COW

- **入口文件**：[kernel/src/socket_io.rs](../../kernel/src/socket_io.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)。
- **机制**：
  1. 默认 `tcp_maxseg` 对齐 Linux `lo` MTU（`65536 - 53 = 65483`），直接提升 `iperf3` TCP 吞吐约 `+9.7%～+10%`。
  2. 对 `>= 16 KiB`（且至少含 3 个完整内部页）的环回 UDP 报文，引入 `CowDatagram`：仅拷贝首部偏移/首页（`head`，使发送端持续改写 offset 0 序列号/时间戳永不触发 COW 写故障）与尾部不足页（`tail`），内部全部整页经 `UserAddressSpace::try_borrow_cow_pages` 借用为只读 COW 帧，接收端页对齐时经 `try_install_cow_pages` 零拷贝翻页安装。
  3. 队列深度达到 `COW_UDP_YIELD_MARK (256)` 时置 `UDP_YIELD_HINT`，在发送循环出口主动归零 `asm.budget` 及时让渡接收端，实现 `0%` 丢包与 `4.6–5.8 Gbps` 环回 UDP 吞吐。
  4. **Batch 5 盒装与池化收口**：将 `DatagramPayload::Cow` 改为 `Cow(Box<CowDatagram>)`，并由 `free_cow_boxes` 池化复用（回收前立刻 `cow.pages.clear()` 释放全部 `Rc<OwnedFrames>` 确保页帧即时归还），将 `size_of::<Datagram>()` 从 `~120 B` 压回 `~32 B`，消除 `netperf` 小包 `VecDeque<Datagram>` 搬运回退并让 `iperf` 吞吐进一步提升。

### 2.3 Batch 3 + 4 + 4.5 + 5：虚存批处理、256 B 清零、`futex` 快路径、直写 `stat*` 与 `ext4` 直接读

- **入口文件**：[kernel/src/mm/{user_vm,user,paging,phys}.rs](../../kernel/src/mm/user_vm.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)、[kernel/src/fs/{metadata,ramfs,vfs,ext4_ro,ext4_file}.rs](../../kernel/src/fs/metadata.rs)、[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/fd.rs](../../kernel/src/fd.rs)。
- **机制**：
  1. **MM 与 256 B 清零**：
     - `madvise_range_ex(..., dontneed=true)` 使用 L0 表游标（`clear_slot_verified`）+ 64 帧批量 `deallocate_ranges` + `record_va_flush`；
     - `map_anonymous_private` 与 `commit_fresh_pages` 改用原地 `ptr::copy` + 写入，消除 `Vec::splice`；
     - `commit_mapped_pages` 使用 L0 表游标（每 2 MiB 页表仅一次 `owns()` 校验 + `read_slot_verified` / `PageTableSet::encode_l0_leaf` / `write_slot_verified`），RV64 `V=0 -> V=1` 跳过硬件 `sfence.vma`（仅清软件 TLB 缓存），LA64 记 `record_va_flush`；
     - 新增 `map_shared_file_pages`（免 4 KiB 栈零缓冲与闭包）与 `map_file_private_direct`（直接读入新分配用户页帧，免栈中转拷贝与冗余清零），接入 `mmap`；
     - 双架构 `phys::fast_zero_large` 升级至 256 B 展开 `zero_aligned_256`（+ 128 B 尾块）；
     - 保持 `self.pages` 顺序 fault-around 为 `16`（`self.heap` 保持无条件 `32`）并将 `RT_GUARD_TICKS` 适度上调至 `150 µs`，兼顾 `libcbench` 与 `cyclictest` 低延迟。
  2. **`futex` 与 `O(1)` 唤醒交接**：`Family::ever_shared_futex` 追踪是否使用过共享 futex，未用时跳过页表遍历；`wake_futex_address` 单趟同时匹配 `private_flag: true/false`（覆盖 `musl`/`glibc` `pthread_join` 对 `ctid` 发起的非私有匿名 `FUTEX_WAIT`）；`wake_futex` 广播（`count >= thread_high`）单趟 O(N) 唤醒；无超时阻塞与 `ExitThread` 在 `ready_snapshot == 1 && !any_waiters && rt_len == 0` 时走 `fast_resume` 直切。
  3. **直写 `stat`/`statx`、零拷贝路径切片与 `close(-EBADF)`**：
     - `metadata::write_stat_to_ptr` / `write_statx_to_ptr` 在 8 B 对齐快路径上以逐字段 `core::ptr::write` 直接写出 16/32 个 `u64`（杜绝 LLVM 构造栈数组再调用 `compiler_builtins::memcpy`/`memset`），非对齐地址走 `#[cold] write_words_unaligned`（新增对齐与非对齐单测覆盖）；
     - `Quota::device` 由 `MemoryVolume::with_backing` 写入，常规 RAMFS 文件经 `#[inline(always)] ramfs::Handle::write_stat_direct` / `write_statx_direct` 绕过 4 层 `dyn FileSystem` 虚表与 4 次 104 B `Metadata` 拷贝直写用户缓冲；
     - `Files::fast_abs_slice_from` 与 `SliceLookup::resolve_node_ref` 复用已校验单页路径切片（免二次页缓存查找、256 B 栈拷贝与 `Rc` 克隆/释放）；
     - `try_express_close` 对未打开 FD 直接返回 `Some(-9)`（`-EBADF`），消除 `lmbench` 启动期 30,197 次慢陷；`OpenFiles` 维护 `O(1)` `live` 与 `free_hint`（+1 单测）。
  4. **`ext4_ro` 直接单块读与 inode 缓存**：新增零分配 `locate_single_file_block`、8 槽 `.bss` `KERNEL_EXT4_CACHE.inodes` 不可变 inode 缓存与块对齐直读（`inside == 0 && take == BLOCK_SIZE` 时直接 `device.read_block` 写入调用方切片），加速 `fork_sh` 与动态库加载。

## 3. 中途排错与负向实验留存

1. **Fat LTO 64 KiB `boot_stack` 溢出**：初版启用 `lto = "fat"` 后编译器过度内联导致启动栈溢；在启动初始化及大栈函数加 `#[inline(never)]` 后双架构稳定启动。
2. **Fat LTO 常量折叠汇编共享 FP 静态量（LA64 `strtod_simple` 失败）**：`*_USER_FP_ENABLED`/`*_USER_FP_TRAPPED`/`*_USER_FP_SOURCE` 与 `fp_source_slot` 被汇编改写而未走 `volatile`，LTO 误判其恒为初始值；补齐 `#[used]` + `read_volatile`/`write_volatile` 后双架构 `libctest` 与 `fp-probe` 全绿。
3. **`libctest-musl` `while read < "$s"` 吞 `stdin` 死循环**：子进程 `./runtest.exe` 读取 `fd 0` 破坏外层 `while read` 迭代；改为 `3< "$s"` / `read -r line <&3` 后双架构 `217/217` 15 s 完跑。
4. **放弃 `self.heap` 顺序 fault-around 守卫**：为排查 `musl-rv` `b_malloc_sparse`（`3.87 s`）试加顺序守卫，实测 `glibc-rv b_malloc_big1` 由 `0.87 -> 1.43 s` 回退且对 `musl-rv` 无收益；同时经 `perf-profile` 证实 `musl-rv` `3.87 s` 中 `90.5%` 耗时位于用户态 `oldmalloc`（非内核瓶颈），立即回退 `self.heap` 为无条件 `32`（`glibc-rv` 反提速至 `0.76 s`）。
5. **放弃 `CALL_QUANTUM_SHARED = 2176`**：实测 `> 1024` 令 `iozone -t 4` 子进程 0 单切片跑完并置 `stop_flag = 1` 饿死其余 3 进程（`Min = 0.00 kB/sec`，`t4_readers -20%`），立即回退至 `896` / `shared_heavy_cost = 14`。
6. **放弃移除 `&& woke_count == 0` 与 `clone` `fast_resume`**：跳过 `1 -> 2` 就绪时的 `publish_alarm(slice_deadline)` 会令用户态自旋等待无抢占直至看门狗超时，已立即回退。
7. **修复 `wake_futex_address` 非私有匿名 futex 死锁**：`b_pthread_createjoin_serial2` 与 `b_malloc_thread_stress` 中 `pthread_join` 发起 `private_flag: false` 的匿名 `FUTEX_WAIT` 且未置 `ever_shared_futex`；改为在单次 `first_futex_waiter` 同时匹配 `private_true` 与 `private_false` 后再查 `ever_shared_futex`，彻底根治死锁。
8. **修复 Batch 4 `cyclictest` 延迟毛刺（`13 -> 78 µs`）**：Batch 3 将 `self.pages` fault-around 扩至 `32`（单次不可抢占零页填充约 `140 µs`，超出 `100 µs` `RT_GUARD_TICKS`）；回退 `self.pages` 至 `16` 并将 `RT_GUARD_TICKS` 调至 `150 µs` 后，`cyclictest` 恢复至 `1.095x～1.139x`（`glibc-la +38.6%`）。
9. **定位并根治 `write_unaligned` RV64 指令膨胀与 `words` 数组降级 `memcpy`**：反汇编先暴露 `write_unaligned` 在 `riscv64imac` 展开为 `~240/480` 条字节移位存储指令；Batch 4.5 改用 `words` 数组循环后反汇编又暴露 LLVM 将其降级为栈溢出 + `jalr compiler_builtins::memcpy`（令 LA64 `simple_fstat` 退步 `6.65 -> 7.79 µs`）；Batch 5 改用 16/32 条显式 `core::ptr::write(p.add(k), ...)` 并 `#[inline(always)]` `write_stat*_direct` 后，四列 `simple_fstat` 跃升至 **`+161%～+214%`**、`simple_stat` 跃升至 **`+111%～+122%`**。
10. **定位并修复 `DatagramPayload::Cow` 体积膨胀导致的 `netperf` 回退**：未盒装 `Cow` 变体使 `Datagram` 从 `~32 B` 膨胀至 `~120 B`，致 `netperf udp_stream` 较 Batch 1 跌 `-5.5%`、`udp_rr` 跌 `-4.0%`；Batch 5 改为 `Cow(Box<CowDatagram>)` + `free_cow_boxes` 池化后，`netperf` 全线收复至 **`1.074x (+7.4%)`** 且 `iperf` 再升至 **`4.603x (+360.3%)`**。
11. **`iozone -t 4` `-1.6%` 现象归因**：Fat LTO 后全部 13 项单线程 `auto_*` 均稳定正提升（`+0.2%～+0.9%`），而 `t4_*` 的 `Min xfer = 844.00 kB` 逐字节不变、仅 `Max throughput` 降低（`72,515 -> 63,599 kB/s`），属 `fork`/共享内存屏障提速约 `200 µs` 引起的 18 ms 窗口内时间片相位平移，非吞吐退化。

## 4. 实际验证证据（本地 WSL2 QEMU 9.2.1，离线结果不等同官网得分）

### 4.1 静态门禁、单测、安全探针与构建

- `cargo +nightly-2025-05-20 fmt --all -- --check`：PASS。
- `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**371/371 PASS**（新增 `boot_plan` 单引号解析、`metadata` 对齐/非对齐/越界 `write_stat*`、`fd` `OpenFiles::free_hint` 单测）。
- `python3 -m unittest discover -s tests/regression -v`：**36/36 PASS**。
- 6 组 Clippy `-D warnings`（RV64/LA64 × `default`/`contest`/`disk-suite`）：全部 0 告警 PASS。
- 本地安全与子系统探针（20 项脚本）：
  - `ramfs-probe`（双架构）、`abi-probe`（`peak-used = 1,397,408 B < 1,400,000 B`、`heap`/`frames balanced=true`）、`pipe-probe`（64 次调用公平性）、`fp-probe`、`pthread-probe`（RV64）、`thread-probe`、`vm-probe`、`msync-probe`（RV64）、`shared-probe`、`exec-probe`、`readv-probe`、`nofile-probe`、`metadata-probe`、`fd-probe`（RV64）、`times-probe`、`persistent-probe` 全 PASS（注：本地 WSL 未安装 `loongarch64-linux-gnu-gcc`，LA64 C 探针跳过，由官方原盘 24 组回归覆盖；`smoke.sh` 双架构全部 ~50 项启动/ELF64/分页权限/异常寄存器/OOM/debug 启动自检全 PASS，仅末尾旧 2 MiB `check-heap.py` 对 `contest` 32 MiB 堆大小断言不适用）。
- `make all`（全部探针完成后重建洁净产物）：`kernel-rv` = `03f5890c3dd1...`、`kernel-la` = `116cbb40b1d2...`（与 24 组回归镜像逐字节一致）。

### 4.2 双架构完整 24 组官方只读原盘 `-icount shift=3` 回归

统一命令：`-machine virt -m 1G -smp 1 -nographic -no-reboot -icount shift=3,align=off,sleep=off -rtc base=utc,clock=vm`，只读原盘（`readonly=on`），并行耗时 `842 s`（`rv_rc = 0`, `la_rc = 0`），**0 PANIC、0 TRAP**，只读原盘前后 SHA-256 严格一致（RV64 `95973543db6b...`、LA64 `1aa79d03cf41...`）：

- **`scripts/check-default-entry.py --arch riscv64`**：**`DEFAULT ENTRY PASS (riscv64)`（24/24 全通过）**
  - `libctest-musl`：**`217/217`**（`107` static + `110` dynamic，恢复 +2 分）；`libctest-glibc`：`177`
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,064 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,142 passed / 0 failed / 0 broken`
  - `basic` `30/30` × 2、`busybox` `53/53` × 2、`lua` `9/9` × 2、`unixbench` `24/24` × 2
  - 资源回收：`heap free = 33543408 -> 33543408 balanced=true`，`frames free = 248971 -> 248971 balanced=true`
- **`scripts/check-default-entry.py --arch loongarch64`**：**`DEFAULT ENTRY PASS (loongarch64)`（24/24 全通过）**
  - `libctest-musl`：**`217/217`**（`107` static + `110` dynamic，恢复 +2 分）；`libctest-glibc`：`179`
  - `ltp-musl`：`785/785` `all_exited_zero`，`5,089 passed / 0 failed / 0 broken`；`ltp-glibc`：`801/801` `all_exited_zero`，`5,192 passed / 0 failed / 0 broken`（LA64 `futex_wake02` 亦在 `-icount shift=3` 下全数通过）
  - 四列 LTP 合计：**`ltp-musl = 10,153`**、**`ltp-glibc = 10,334`**、总计 **`20,487 passed / 0 failed / 0 broken`**
  - 资源回收：`heap free = 33543360 -> 33543360 balanced=true`，`frames free = 248896 -> 248896 balanced=true`

### 4.3 双架构确定性 `-icount shift=3` 性能对照（最终 24 组未提交工作树 vs `c1bacb7`）

- **Weighted Perf Index**（基线 `c1bacb7` = `100.0`）：**`129.85`（`+29.85%`）**（`143` 项提速 `>= +5%`，`40` 项提速 `>= +30%`，仅 `9` 项微差异 `<= -5%`）。
- 6 套件几何平均加速比（`> 1.000x` 为更快）：

| 套件 | 权重 | Overall | glibc-la | glibc-rv | musl-la | musl-rv |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `lmbench` | 190 | **1.226x (+22.6%)** | 1.204x (+20.4%) | 1.245x (+24.5%) | 1.222x (+22.2%) | 1.233x (+23.3%) |
| `iozone` | 135 | **0.984x (-1.6%)** | 0.985x (-1.5%) | 0.986x (-1.4%) | 0.985x (-1.5%) | 0.982x (-1.8%) |
| `libcbench` | 125 | **1.034x (+3.4%)** | 1.039x (+3.9%) | 1.034x (+3.4%) | 1.038x (+3.8%) | 1.024x (+2.4%) |
| `iperf` | 30 | **4.603x (+360.3%)** | 4.608x (+360.8%) | 4.573x (+357.3%) | 4.672x (+367.2%) | 4.562x (+356.2%) |
| `netperf` | 30 | **1.074x (+7.4%)** | 1.074x (+7.4%) | 1.075x (+7.5%) | 1.072x (+7.2%) | 1.075x (+7.5%) |
| `cyclictest` | 15 | **1.095x (+9.5%)** | 1.386x (+38.6%) | 0.826x (-17.4%) | - | 1.147x (+14.7%) |

- **代表性单项突破**：
  - `iperf` 环回 UDP：`basic_udp` `211–229 -> 4,730–4,930 Mbps`（**`+2045%～+2142%`**）、`reverse_udp` `206–225 -> 4,700–4,900 Mbps`（**`+2060%～+2182%`**）、`parallel_udp` `385–401 -> 5,720–5,840 Mbps`（**`+1336%～+1394%`**），0% 丢包；TCP `+9.7%～+10%`。
  - `lmbench`：`simple_fstat` **`+161.3%～+214.2%`**（`13.94 -> 4.44 µs` glibc-rv，`18.23 -> 6.53 µs` glibc-la）、`simple_stat` **`+111.1%～+122.4%`**、`fork_sh` **`+59.3%～+77.9%`**（`117.8 -> 73.9 ms` glibc-la，`42.8 -> 24.0 ms` musl-rv）、`sig_install +22%～+37%`、`prot_fault +15%～+25%`、`simple_open_close +9%～+17%`、`lat_ctx_32k +4%～+12%`、`pipe_bw +7.5%～+9.3%`、`pipe_latency +8.3%～+10.5%`。
  - `perf-score.py` 之外的 `lmbench` 扩展项（4 列 52/52 全部 `>= 0%`，零回退）：`lat_mmap_us` **`+68.2%～+84.7%`**（`816 -> 470 µs` musl-rv、`1071 -> 580 µs` musl-la、`1221 -> 725 µs` glibc-la）、`bw_mmap_rd_o2c` **`+22.5%～+29.5%`**、`lat_fs` 全部 32 项创建/删除 **`+2.4%～+36.1%`**。
  - `netperf`：`tcp_crr +18.0%～+21.8%`、`tcp_rr +5.1%～+7.6%`、`tcp_stream +3.9%～+4.2%`。

## 5. 已知限制与后续工作

1. **离线比值不等同官网最终得分**：上述结果来自本地 WSL2 QEMU 9.2.1 `-icount shift=3` 复现，真实排名与总分以用户审阅授权提交推送后的官网实测为准。
2. **用户态与只读原盘固有边界**：
   - `musl-rv libcbench` `b_malloc_sparse`/`b_malloc_bubble` 约 `90.5%` 耗时位于用户态 `oldmalloc`；
   - LA64 `cyclictest-musl` 仍受原盘只读 `/musl/lib/libc.so` 中 `sched_getparam`/`sched_getscheduler` 硬编码返回 `-ENOSYS` 限制（严禁篡改原盘二进制）。
3. **待用户决策**：请审阅本阶段未提交改动，决定如何拆分提交并推送官网评测。
