# 阶段记录：双架构 COW `fork`、零拷贝 I/O 与管道/环回网络/调度热路径优化（2026-12-02）

## 问题与目标

基于 `e03915b` 官网实测（LTP 四列 `2556/2556/2538/2554 = 10204`，总分约 `2287`，较 `713b40b` 跃升约 +350 分）与服务器基线 `run.wKxNe4xb` 剖析：
1. **整盘时长约束**：LA64 `default-entry-check` 耗时 `3428 s`（距 3600 s 上限仅剩 `172 s`），其中 `lmbench` 与 `iozone` 合计占约 78% 耗时；若不先压缩热路径耗时，后续难以安全继续扩充 LTP。
2. **四类热点瓶颈**：
   - `fork_copy` 对全部私有页（含只读 `.text`/`.rodata`）急切分配并拷贝 4 KiB 帧（LA64 `fork+exit` ~`4990 µs`）；
   - `read_file`/`write_file` 每次栈上零填充 4 KiB 缓冲并重复 2–3 次软件页表遍历；
   - `pipe` 固定 4 KiB 环缓冲且按字节取模拷贝（`bw_pipe` 仅 `30 MB/s`），`socket_io` 流缓冲仅 16 KiB 且单次收发截断 4 KiB（`iperf` TCP 仅 `182 Mbps`），UDP 接收队列仅 16 包；
   - `run_family` 每次系统调用全量重扫全部 `FileWaiting` 线程并走完整 `service_file` + 页表遍历（`lat_ctx 96` 线性膨胀至 `1069 µs`）。

目标：按真实 Linux/POSIX 语义优化上述热路径，同步压缩双架构整盘耗时、提升 `lmbench`/`iperf`/`iozone` 吞吐，并保持 24/24 组零回归、460/460 LTP 零 `TFAIL`/`TBROK` 与 100% 帧堆守恒。

## 设计与关键实现

1. **双架构写时复制（COW）`fork`（`kernel/src/mm/user.rs`、`kernel/src/mm/user_vm.rs`、`kernel/src/user.rs`、`kernel/src/process.rs`）**
   - `UserFrame` 新增 `Cow(Rc<OwnedFrames>)`；`UserPage::effective_pte_permissions()` 对 `Cow` 页硬件清除写位（保留逻辑 `page.permissions.write`）。
   - `UserAddressSpace::fork_cow` 对只读私有页直接共享帧且不改父 PTE；对可写私有页通过 `Rc::try_new_uninit()` 无泄漏升级为 `Cow`，父子 PTE 均降级为只读并置 `tlb_dirty = true`；`ActiveRoots::run_cached` 在同根复用前检查 `take_tlb_dirty()` 并执行 `paging::flush()`。
   - `UserEvent::PageFault` 优先识别双架构写缺页（RV64 `scause=15`，LA64 `ecode=2|4`）并调用 `resolve_cow_fault`：`Rc::strong_count == 1` 时零拷贝原地恢复 `Private` 与写位，`> 1` 时分配新帧拷贝 4 KiB 后更新 PTE。
   - `copy_to_user` 收紧为 `&mut self` 由编译器静态保证全内核写入路径均按需触发 COW 拆页；`check_writable` 识别 `is_cow_writable`；`MADV_DONTNEED`、`mprotect`、`mremap` 同步适配 `Cow`。
   - 保留 `fork_copy` 急切拷贝供 `user_probe` 既有隔离/回滚探针使用；新增宿主单测 `fork_cow_shares_breaks_on_write_and_reclaims_frames`。

2. **单页零拷贝文件 I/O 与按需扩栈（`kernel/src/mm/phys.rs`、`kernel/src/mm/user.rs`、`kernel/src/file.rs`、`kernel/src/process.rs`）**
   - `copy_from_user`/`copy_to_user` 增加单页快速路径（单次软件页表翻译完成校验与定位）。
   - `phys::with_identity_slice`/`with_identity_slice_mut` 与 `UserAddressSpace::try_with_private_read_slice`/`try_with_private_write_slice` 仅对非 `UserFrame::Shared`（确保与 RAMFS 文件页不别名）的单页用户缓冲直传 `filesystem.read_at`/`write_at`，消除 4 KiB 栈清零与中转拷贝；跨页或共享文件映射退回 `#[cold]` 缓冲路径。
   - 遵循 Linux `expand_stack()` 语义：记录当前线程用户栈指针 `current_sp`，当内核 `copy_to_user` / `try_with_private_write_slice` 写入位于 `[sp - PAGE_SIZE, USER_VA_END)` 且尚未映射的栈页时自动调用 `grow_stack_page` 并标记 `tlb_dirty`（修复 64 KiB 管道下 `epoll_wait01` 栈上 `char buf[65536]` 直接 `read()` 触发 `-EFAULT`）。

3. **64 KiB 惰性增长管道与 256 KiB 环回 Socket（`kernel/src/pipe.rs`、`kernel/src/file.rs`、`kernel/src/socket_io.rs`）**
   - `pipe::CAPACITY` 扩至 Linux 默认 `65536`（`PIPE_BUF` 保持 `4096`），底层环改用惰性增长 `Vec<u8>`（初始 0 B，按需 4 KiB 起步倍增至 64 KiB，避免 `hackbench` 400 管道耗尽 16 MiB 根堆）；`peek`/`write` 改用分段 `copy_from_slice`，新增 `peek_slices`/`write_with` 使 `pipe_io` 零栈缓冲直传最高 64 KiB。
   - `socket_io` 将 `STREAM_CAP` 扩至 `262144`、`QUEUE_CAP` 扩至 `128`；流式 `socket_recv` 直接从 `rx.as_slices()` 拷贝到用户空间，流式 `socket_send` 取消 4 KiB 上限按页直传 `rx.extend`。
   - 同步更新自研探针 `tests/user/pipe.c` 与 `tests/user/proc-stat.c` 中对旧 4 KiB 管道容量的硬编码断言。

4. **阻塞文件等待 O(1) 就绪预检（`kernel/src/file.rs`、`kernel/src/process.rs`）**
   - 新增 `Files::is_file_wait_ready` 针对管道/Socket/EventFd 做 O(1) 就绪判断；`run_family` 在重扫 `State::FileWaiting(request, deadline)` 时先判 `deadline` 到期或 `is_file_wait_ready`，跳过未就绪阻塞线程，避免 `lat_ctx 96` 每次切换重复执行 95 次完整 `service_file` 与页表遍历。

## 验证证据（未提交工作树，基于 `e03915b`）

- **本地门禁**：`cargo fmt --all --check`、`make check`（**349/349** 宿主单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`)、**29/29** Python 回归与 `make all` 全通过。
- **服务器四步串行验收（同一未提交源码，复用只读 `run.OUXVQt2c`，1 GiB 单核，<=16 宿主逻辑 CPU，带 `</dev/null`）**：
  - 默认内核产物 SHA-256：`kernel-rv` `31d7651a65381987dfe2479fc91c06ba6382102e1e7ba930a24cfbe6d1f3cb05`，`kernel-la` `7d8a449caf3e26fb75161009883d6516a0338001d49f79398822c9728c9707e0`；
  1. `pthread-check`（`run.CKGu2egG`）：退出码 `0`
  2. `contest-check`（`run.rwJdYYt9`）：退出码 `0`
  3. `aux-disk-check run.OUXVQt2c`（`run.RkGwugIN`）：退出码 `0`
  4. `default-entry-check run.OUXVQt2c`（`run.VFrWvvZv`，`logs/default-entry.agesUCcQ`）：退出码 `0`
     - **RV64**：**24/24 组 PASS**，耗时 **`2103 s`**（较基线 `2948 s` **-845 s / -28.7%**，余量 `1497 s`），`1006` ELF，`ltp-musl` **460/460 (`passed=2554`)**、`ltp-glibc` **460/460 (`passed=2557`)**，`failed=broken=warnings=0`，帧与堆 `balanced=true`，只读原盘 SHA-256 不变。
     - **LA64**：**24/24 组 PASS**，耗时 **`2230 s`**（较基线 `3428 s` **-1198 s / -35.0%**，余量 `1370 s`），`1006` ELF，`ltp-musl` **460/460 (`passed=2539`)**、`ltp-glibc` **460/460 (`passed=2557`)**，`failed=broken=warnings=0`，帧与堆 `balanced=true`，只读原盘 SHA-256 不变。
- **关键性能前后对比（`run.VFrWvvZv` vs `run.wKxNe4xb`）**：
  - `iperf` TCP：`182 Mbps` -> **`1.53 Gbps`**（**8.4×**）；
  - `lmbench Pipe bandwidth`：`30.18 MB/s` -> **`360.8–409.4 MB/s`**（**12–13.5×**）；
  - `lmbench fork+exit`：`4990 µs` -> **`1836 µs`（RV64）/ `3508 µs`（LA64）**；
  - `lmbench lat_ctx 96`：`1069 µs` -> **`617 µs`（LA64）**；
  - `lmbench File write bandwidth`：`210 MB/s` -> **`255 MB/s`（LA64）**；
  - `iozone` 单线程写/读（LA64）：`77/81 MB/s` -> **`82/91 MB/s`**。

## 已知限制与后续工作

- `iozone` 1 KiB 读写仍受 `UserEvent::File` 往返 `run_family` 固定开销（约 `10 µs`/次）制约，后续可进一步做常见 `read`/`write` 轻量路径或继续聚焦第二阶段高 ROI LTP 扩充（当前双架构均已腾出 **1370–1497 s** 时间余量，可直接支撑向 `4000+/列` 扩充）。
- 本阶段改动留在未提交工作树，待用户审阅并授权后再提交与推送。
