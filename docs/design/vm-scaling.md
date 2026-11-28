# 可扩展用户虚存、按需栈增长与 `/proc/self/smaps` + `readlinkat`

## 设计目标与边界

Phase 2b（对应 [roadmap.md](../roadmap.md) Phase 2 第二阶段）围绕 Phase 2a `run.ziTEJ5Wn` 在官方只读盘 `libc-bench` 基线暴露的真实瓶颈推进：
1. **可扩展用户虚存与 `8 MiB` `disk-suite` 内核堆**：取消静态小上限与每次 `mmap`/`munmap`/`mprotect` 的全表扫描/影子页表复制开销，把 `UserVm` 迁至 `O(log P)` 排序页查找、增量游标分配与就地页表更新，同时保持非 `disk-suite` / `heap-probe` 与宿主单测的 `2 MiB` 堆不变。
2. **双架构按需栈增长**：允许用户栈在固定最高 `8 MiB` 保留区（`[STACK_GROW_LOW, USER_VA_END)`）内通过 `UserEvent::PageFault` 自动扩展，使 `libc-bench` 中包含大栈数组（如 `void *p[10000]`，约 `80 KiB`）的测试函数不再触发初始 `64 KiB` 栈越界 `SIGSEGV`。
3. **`/proc/self/smaps` 与 `SYS_READLINKAT (78)`**：为 `/proc/self` 别名、`smaps` 映射统计（`Size:`、`Rss:`、`Private_Dirty:`）与 `readlinkat(78)`（`/proc/self`、`/proc/self/exe`、`/proc/<pid>/exe`）提供真实只读导出与进程执行路径跟踪，解除 `libc-bench` `print_stats` 全零统计与 `glibc` 静态二进制 `78` 号未支持告警。

## 关键不变量

1. **分级堆预算与惰性预约**：
   - [heap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/heap.rs)：`HEAP_BYTES` 在 `cfg(feature = "disk-suite")` 下设为 `8 * 1024 * 1024`（`2048` 物理帧），其余构建（含 `heap-probe` 与宿主单测）保持 `2 * 1024 * 1024`，守住原 `2 MiB` 堆回归语义与帧核算平衡。
   - [mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)：`MAX_HEAP_BYTES = 64 * 1024 * 1024`；`UserHeap::new` 不再预先全量 `try_reserve` 全部上限页向量，而由 `set_break` 与 `fork_copy_inner` 按需调用 `try_reserve` 增量扩容，并在收缩时通过 `partition_point` 截取有序页集合 `unmap_heap_pages`。
2. **`UserVm` 有序分页与就地页表更新**：
   - [mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) 与 [mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)：`MAX_MAP_BYTES = 64 * 1024 * 1024`、`MAX_VM_PAGES = 49152`、`MMAP_END = STACK_GROW_LOW`。
   - `self.pages` / `heap.pages` 经 `insert_page_sorted` 按页地址严格升序维护，`owned_page` 采用二分查找 `O(log P)`；`find_mapping` 依托 `mmap_cursor` 与有序间隙跳跃完成映射槽分配并回写游标。
   - `map_region`、`unmap_region` 与 `protect_region` 直接对共享活动根页表执行就地修改与回滚，仅当 `#[cfg(feature = "user-probe")] self.vm_table_budget.is_some()` 时保留 `shadow_tables()` 预算路径，兼容既有 `probe_vm_table_budget` 故障注入探针而不影响竞赛路径性能。
3. **双架构按需用户栈边界**：
   - `MAX_STACK_BYTES = 8 * 1024 * 1024`，`STACK_GROW_LOW = USER_VA_END - MAX_STACK_BYTES`，且固定在 `MMAP_END` 之上，避免匿名/文件 `mmap` 侵入栈增长带。
   - [arch/riscv64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/riscv64/trap.rs) 与 [arch/loongarch64/trap.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/arch/loongarch64/trap.rs) 在用户加载/存储页故障时，对落入 `[STACK_GROW_LOW, USER_VA_END)` 且满足 `addr >= sp.saturating_sub(4096)` 的访问返回 `UserEvent::PageFault`（[user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user.rs)）。
   - [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 收到 `UserEvent::PageFault` 后调用 `grow_stack_page` 分配零页并续传 `keep_slice_cursor`；若越界或此前已用 `mprotect(..., PROT_NONE)` 保护（由 `user_vm.rs` 单元测试覆盖），仍按常规缺页失败向用户态递送 `SIGSEGV`。
4. **`/proc/self/smaps` 与 `SYS_READLINKAT (78)`**：
   - [syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 接入 `SYS_READLINKAT = 78` 至 `SyscallOutcome::File`；[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 实现 `Files::readlinkat`，解析 `/proc/self` -> `<pid>`、`/proc/self/exe` 与 `/proc/<pid>/exe` -> `Process::exec_path`，按 POSIX 语义校验非法参数、缓冲大小与截断写入。
   - [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 的 `resolve_exec_image` 返回 `(node, size, resolved)` 并跟踪 `Process::exec_path`（跨 `fork` 继承、`execve` 更新），`refresh_proc` 调用 `memory_stats_kib()` 更新当前 `ProcTask` 的 `vm_kib`/`rss_kib`/`private_dirty_kib` 与 `ReadOnlyProc::set_current_pid`。
   - [fs/procfs.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/procfs.rs) 暴露 `ProcKind::Smaps` 与 `/proc/self` 解析，输出 `00010000-00011000 rw-p 00000000 00:00 0 [heap]` 及真实 `Size:`、`Rss:`、`Private_Dirty:`，满足用户态 `print_stats` 解析要求。

## 实测结果与保留缺口

- RV64 与 LA64 `/musl/libc-bench` 在 Phase 2b 均已**全量完成 27 项子测并 `exited=0`**，全部打印有效 `time`、`virt`、`res`、`dirty`，帧与根堆均守恒回收。
- RV64 与 LA64 `/glibc/libc-bench` 已各自突破至第 6 项 `b_malloc_big2`（打印 6 组真实计时与 `/proc/self/smaps` 内存指标，`unsupported syscalls count=0`），随后因单核 `smp=1` 协作调度尚无周期时间片抢占而在多线程负载（`b_malloc_thread_stress` 方向）触发 `180 s` 超时（由 Phase 2c/3 的 `futex` 竞争协同让出 / 时间片抢占及动态 `libctest` 跟进）；RV64 `/musl/libc-bench` 还记录 `158` 次 `233`（`madvise`）。

## Phase 2d 私有匿名预约与 glibc 线程 arena

`map_region` 用 `UserFrame::Reserved` 表示首次建立的私有匿名 `PROT_NONE` 页。预约仍占地址和虚拟页额度，这些页没有数据帧和用户叶表项。fork 复制预约记录。首次 `mprotect` 提升权限时，`protect_region` 先收齐清零帧，随后安装叶表项，最后发布权限与帧所有权。准备帧不足时，临时帧随局部对象回收，原预约保留。已经拥有数据帧的页改成 `PROT_NONE` 后保留其数据。

RV64 与 LA64 共用该机制。单次映射上限为 128 MiB，地址空间页记录上限为 65536，`disk-suite` 堆为 16 MiB。无可用地址提示时，64/128 MiB 的请求优先查找 64 MiB 对齐的空段，以减少 glibc arena 的对齐重试。普通可访问匿名映射继续提前分配数据帧，预约元数据以页为单位占用内核堆。结果与已执行门禁见 [Phase 2d 阶段记录](../stages/2026-11-26-phase2d-libctest.md)。

## Phase 3r 私有匿名 `mremap(216)`

`SYS_MREMAP (216)` 在 [file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs) 校验 `flags`（支持 `0` 与 `MREMAP_MAYMOVE = 1`，其余合法位组合返回 `-EOPNOTSUPP`，非法位返回 `-EINVAL`），由 [user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) 的 `remap_private_anonymous` 执行：
- 源区间必须为页对齐、权限一致的连续私有匿名映射，且不与 `brk` 保留区或信号 restorer 重叠。
- 缩小直接调用 `unmap_region` 回收尾页；扩展优先原地追加零页（`PROT_NONE` 保持 `UserFrame::Reserved`）。
- 原地尾部被占且设置 `MREMAP_MAYMOVE` 时，`move_anonymous_pages` 在候选页表（`shadow_tables()`）上先移除旧 PTE、以原物理帧安装新址 PTE 并映射新尾页，成功后再切换活动表并更新 `self.pages` 地址，确保搬移或页表分配失败时不丢失原映射且不泄漏临时帧。成功后执行双架构 `flush_instructions()`。验证记录见 [Phase 3r 阶段记录](../stages/2026-11-28-phase3r-mremap.md)。
