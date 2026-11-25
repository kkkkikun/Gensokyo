# `MAP_SHARED | MAP_ANONYMOUS` 共享匿名映射与跨进程 futex

承接 [shared-vm](shared-vm.md) 与 [futex-sigpipe](futex-sigpipe.md)，为 RV64 与 LA64 共用内核补齐一般意义的 `MAP_SHARED | MAP_ANONYMOUS`（`flags = 0x21`）页帧所有权与 `fork()` 共享语义，移除此前强制返回 `-95`（`-EOPNOTSUPP`）的阻塞，使跨进程匿名共享内存、`msync`、`mprotect`、`munmap` 与共享 `futex(98)` 统一通过同一套物理页帧池路径运行。

## 设计决策与内存所有权取舍

- **拒绝两条错路**：
  1. 不再返回 `-95` 回避 `MAP_SHARED | MAP_ANONYMOUS`，也不退回分配私有副本（私有副本会破坏 `fork()` 父子双向可见性与共享 `futex` 同键唤醒）。
  2. 不复用基于 `alloc::alloc_zeroed` 从 `2 MiB` 固定内核堆分配单页载荷的 `mm/shared.rs::SharedPage`（该路径面向小尺寸 `ramfs` 文件 lease，用于匿名大映射或高频 `mmap` 会迅速耗尽内核固定堆，与 [elf-lifetime](elf-lifetime.md) 约束冲突）。
- **引用计数物理页框**（[user.rs](../../kernel/src/mm/user.rs)、[user_vm.rs](../../kernel/src/mm/user_vm.rs)）：
  - 在 `MemoryBacking` 新增 `SharedAnonymous` 变体，在 `UserFrame` 新增 `SharedAnon(Rc<OwnedFrames<'pool, 'storage>>)`。
  - 每次 `map_region` 映射 `SharedAnonymous` 页时，通过 `allocate_user_frame()` 从约 `1 GiB` 的 `FramePool` 分配并清零物理页框，再以 `Rc::try_new(frame)` 包裹为仅含引用计数头的句柄（失败返回 `UserError::OutOfMemory` 并自动归还 `OwnedFrames`）。
  - `fork_copy_inner` 在常规页表与 `heap.pages` 两条遍历中对 `UserFrame::SharedAnon` 仅执行 `shared.clone()`，零字节拷贝即可让父子进程各自独立的用户页表叶指向同一物理页。
  - 若多页 `map_region` 中途发生 `NoFrames`/`OutOfMemory` 或 `shadow_tables` 页表分配失败，未提交的 `fresh` 向量随错误 `Drop`，自动递减引用计数并向 `FramePool` 归还已申请帧，旧 `tables`/`pages` 与原映射字节保持不变。
  - 各进程独立的 `mprotect`（`protect_region`）与 `munmap` / 进程退出（`Drop` / `MAP_FIXED` 替换）只更新本进程页表并释放自身持有的 `Rc` 克隆：只要仍有任一活跃映射持有克隆，物理页及其数据即持续保留；当最后一个持有者释放时，`OwnedFrames::drop` 将物理帧完整归还 `FramePool`，与既有 `frames=...->... live=0` 审计天然闭合。

## syscall 入口、`mprotect`、`msync` 与共享 `futex`

- **`mmap` 与标志分发**（[file.rs](../../kernel/src/file.rs) `memory_inner`）：
  - `flags & 3 == 0` 仍返回 `-22`（`-EINVAL`），`flags & 3 == 3`（如 `MAP_SHARED_VALIDATE`）仍明确返回 `-95`（`-EOPNOTSUPP`）。
  - 当 `flags & 0x20 != 0`（`MAP_ANONYMOUS`）且 `flags & 3 == 1`（`MAP_SHARED`）时，沿与 `MAP_PRIVATE | MAP_ANONYMOUS` 完全相同的 `find_mapping`/`MAX_MAP_BYTES`/`offset` 对齐/`MAP_FIXED` 规则调用 `space.map_region(..., MemoryBacking::SharedAnonymous)`，忽略 `fd`（如 `-1`）。
- **`mprotect` 与 `msync` 一致性**：
  - `UserFrame::may_write()` 对 `SharedAnon` 返回 `true`（对齐 Linux `shmem_zero_setup` 行为，允许从 `PROT_NONE`/`PROT_READ` 升级至 `PROT_READ | PROT_WRITE`），同时某一子进程降权至 `PROT_READ` 仅修改该子进程页表，不影响父进程写或子进程对父进程新写入的读取。
  - `sync_mapped_range`（`SYS_MSYNC = 227`）检查页归属并执行全序内存栅栏；因 `SharedAnon` 直接映射规范物理页且无脏页缓存副本，可对齐 `FileShared` 正常返回 `0`，并在部分 `munmap` 后返回 `-12`（`-ENOMEM`）。
- **跨进程共享 `futex(98)` 键复用**：
  - [process.rs](../../kernel/src/process.rs) `futex_key` 对非 `FUTEX_PRIVATE_FLAG` 请求调用 `space.mapping_at(uaddr)` 取精确物理地址构造 `Key::Shared(mapping.physical)`；由于 `fork()` 后父子进程的 `SharedAnon` 页映射到相同物理地址，原生 `FUTEX_WAIT`/`FUTEX_WAKE`/`FUTEX_WAIT_BITSET`/`FUTEX_WAKE_BITSET` 自动在父子进程间精确匹配唤醒，同时 `FUTEX_WAIT_PRIVATE` 继续与任务 `pid`/`incarnation` 隔离。

## 双架构验证与边界

- 全部机制改动位于架构无关的内核模块（[user.rs](../../kernel/src/mm/user.rs)、[user_vm.rs](../../kernel/src/mm/user_vm.rs)、[file.rs](../../kernel/src/file.rs)），已通过 `304` 项宿主单测（含新增 `shared_anonymous_shares_across_fork_and_reclaims_on_last_drop` 与 `shared_anonymous_protections_and_allocation_rollback`）、4 组 Clippy `-D warnings`、RV64 `vm-probe`（已将旧 `0x21 == -95` 断言更新为 `0x23 == -95` 与 `0x21` 分配释放往返），以及 RV64/LA64 双架构 `proc-stat` 正反例探针（`MAP_SHARED | MAP_ANONYMOUS` 跨 `fork` 双向写、`PROT_NONE` 保留与子降权隔离、`msync`、`FUTEX_WAIT`/`WAKE`/`BITSET`、`children=29 reaped=30` 与帧/堆完全平衡）。
- **明确边界**：
  - 不依赖内核 `2 MiB` 堆装载载荷，但每个映射页仍占用一个 `Rc<OwnedFrames>` 控制块并受全局 `MAX_MAP_BYTES`（`16 MiB`）与 `MAX_VM_PAGES`（`8192`）有界上限约束。
  - 仍无独立 `mremap`、共享匿名与非单调文件大小缩容、或 POSIX 命名信号量/文件锁；`futex` 仍不含 PI/requeue 等高级操作（沿用 [futex-sigpipe](futex-sigpipe.md) 边界）。
