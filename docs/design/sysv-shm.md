# 进程族内 System V 共享内存与 `sync`

2026-11-27（Phase 3b）。原盘 `iozone` 四进程吞吐入口（`-t 4 -i 0 -i 1 -r 1k -s 1m`）在创建共享内存段时命中未实现的 `shmget(194)`，自动测量期间另调用了 2 次 `sync(81)`。本设计在 `Family` 生命周期内接入 `shmget(194)`、`shmctl(195)`、`shmat(196)`、`shmdt(197)` 与 `sync(81)`。

## 对象关系与所有权

- **核心表**：[shm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/shm.rs) 定义 `ShmTable<'pool, 'storage>`，由 `Family` 独占持有；每个段持有 `Vec<Rc<OwnedFrames<'pool, 'storage>>>`（从启动 `FramePool` 分配并清零）、`key`、`requested_size`、`mode`、`cpid`/`lpid`、`atime`/`dtime`/`ctime`、`nattch` 与 `removed` 标志。
- **地址空间映射**：[user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs) 抽出共享的事务提交逻辑 `commit_mapped_pages`，新增 `UserAddressSpace::map_shared_frames`，将段的 `Rc<OwnedFrames>` 以 `UserFrame::SharedAnon` 直接映射至非活动用户地址空间，与既有 `MAP_SHARED | MAP_ANONYMOUS` 共用 `fork_copy`、`mprotect`、`unmap_region`、`msync` 与 `futex` 路径。
- **每进程挂载表**：`Process` 持有 `shm_attaches: Vec<ShmAttach>`（记录 `shmid`、起始虚地址与整页长度），使 `shmdt(shmaddr)` 无需用户传入长度即可按 Linux ABI 精确卸载整段。

## 关键不变量与生命周期

- **有界分配**：最多 `64` 个段、单段最大 `16 MiB`；`shmget` 逐页分配并清零，任意失败路径由 `Vec` / `OwnedFrames::Drop` 自动归还已分配帧。
- **`fork` / `execve` / 退出 / 族回收**：
  - `fork()` 复制父进程 `shm_attaches` 并通过 `record_fork_attaches` 递增各段 `nattch`（物理页共享由 `UserAddressSpace::fork_copy` 克隆 `Rc` 自动完成）。
  - `execve()` 与 `finish_process()` 调用 `detach_all`，递减 `nattch` 并在 `removed && nattch == 0` 时立即移除段并释放帧。
  - `Family::drop` 在内核根下释放所有进程地址空间及 `ShmTable`，确保任意退出或超时路径下帧 100% 归还。
- **ABI 布局**：`shmid64_ds` 为 112 字节（核对 Linux `uapi/asm-generic/{ipcbuf,shmbuf}.h` 64 位 LP64 布局，RV64 与 LA64 共用），`shmctl` 屏蔽 `IPC_64 (0x100)` 标志并支持 `IPC_RMID`、`IPC_STAT` 与 `IPC_SET`。
- **`sync(81)`**：当前全部可写文件均位于内存支撑的 RAMFS、下层 ext4 只读，执行 `SeqCst` 内存屏障后返回 `0`。

## 已知边界

- 作用域限于单个 `Family`（单核、`SIE=0`、非活动用户根），不提供跨进程族持久化的 SysV IPC 命名空间。
- 未实现 `SHM_HUGETLB`、`SHM_LOCK`/`SHM_UNLOCK` 与 `IPC_INFO`/`SHM_INFO`。
