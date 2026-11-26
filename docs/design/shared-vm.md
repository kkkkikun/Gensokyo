# RAM 文件共享映射

2026-11-25，转换 RAM 文件规范页时保留 `fallocate(KEEP_SIZE)` 预留容量。只映射与逻辑 EOF 相交的页。最后租约结束后，预留范围内增长不重新分配，清零新暴露字节。[阶段](../stages/2026-11-25-fallocate.md)

后续实现的 RAM 共享映射同步见[msync 设计](msync.md)，下文范围与记录按历史快照解释。


2026-11-23，Codex。实现与测试由 AI 推进，开发者未被描述为已独立掌握。验证结果见同日阶段记录；不能由此推断完整 Linux VM 或平台成绩。

## 问题与取舍

上一阶段四个原始 LTP getpid01/getppid01 在测试框架的文件结果区 mmap(MAP_SHARED) 处 TBROK。把 flags 改成接受但仍复制物理页，会破坏父子统计与文件一致性，因此不采用。

现有 RAMFS 的 Vec 可以搬迁、共享 allocator page，不能把它的指针直接写入用户页表。当前采用首次共享时将整个 RAM 文件转换为 canonical 页：每个 payload 独立使用 size=align=4096 的零初始化堆分配，Rc 控制块和 inode 元数据在其他分配中。内核 2MiB 堆来自启动时预留、identity 映射的连续 RAM；FramePool 不会再分配该范围。页只装文件字节，不暴露 allocator 元数据。未共享文件保留原 Vec 与小文件配额行为。

替代方案是给 Node/FileSystem 全链引入 FramePool 生命周期，或者建立全局缓存/回写层。前者会将一次 mmap 扩展成整个 VFS 生命周期改造，后者需要失效与回写协议。本阶段的有界、单 hart、纯 RAM 上层可以由自有堆页直接承担 canonical backing，不擦除借用生命周期、不泄漏 pool frame，也不维护互相漂移的映射/文件副本。代价是堆较小、每页额外控制块/对齐消耗、首次转换会复制整个文件；不宣称是未来磁盘页缓存的最终方案。

## 所有权与关键路径

- `mm/shared.rs::SharedPage` 用 raw allocation/UnsafeCell 存储字节，操作只做受界限检查的 raw copy，不创建跨用户执行的 Rust 字节引用。Rc/NonNull 使其不能跨 hart 共享；当前所有服务在 kernel root、SIE=0、唯一 hart 执行，DMA 不引用这些页。
- `ramfs::Handle::shared_pages` 准备完整 canonical 页集合，再替换 FileData 和 payload 配额账本。页数按 EOF 向上取整，尾页初始零填充；整页超过 EOF 用无物理页的保留记录。转换失败保留原字节、长度与账本。转换成功后若后续页表事务失败，可以保留 inode 缓存及其实际配额；这不是 mmap 已安装，也不能假称 heap 未变化。
- 一个 mmap 有一个 Rc MappingLease，持有旧 inode Handle。每个页记录和 fork 子进程克隆 lease；只有所有继承、PROT_NONE、EOF 保留记录都释放后，lease 才消失。unlink/最后 close 不使映射失效，同名新文件是不同 inode。Node 最终释放回收缓存和配额。
- `file.rs::memory` 验证 fd 和 VFS writable 能力，当前只给 RAM Node 开放文件共享；offset 不改变 open-description offset。read/write、MAP_SHARED 别名、fork 继承均指向同一 payload；MAP_PRIVATE 仍是快照式 eager copy。
- `UserFrame::{Private,Shared}` 区分唯一 pool frame 与 canonical lease。fork 复制 private 数据，shared 只克隆 owner；页表仍为子进程独立。map/unmap/mprotect 继续先构建候选表，全部成功再交换，失败不改旧 root/字节/权限。brk 区域被 MAP_FIXED 替换时，retired 列表也持有同类 owner，TLB 失效后再释放。
- SharedPage 的 physical address 只在 unsafe identity-heap 前提下取得。页表中的每个 leaf 有存活 owner；所有立即回收都依赖既有 inactive root、全 TLB 失效、无 Rust user borrow 的调用约定。内核同一物理页的 U=0 identity alias 不授予其他内核页的用户访问。

## 权限、EOF 与明确边界

共享写要求原 fd 为 O_RDWR 且文件后端可写。只读 fd 创建的映射即使起初 PROT_NONE/READ，后续 mprotect 也不能升级写；权限上限随共享记录继承，不取决于 fd 是否已关闭。已有 private 行为不变。

尚无 inode→进程映射反向索引及跨空间失效机制。因此有 lease 时，任何改变文件长度的 truncate/扩展 write 返回 EBUSY，原 EOF/字节/权限不变；同长度 truncate 允许。最后 lease 释放后可截断、扩展，重新生成存储且新字节归零。此限制明确不等同 Linux 完整截断语义，不能通过静默更换 backing 留下旧 PTE。整页 EOF 的用户访问沿既有路径成为 SIGBUS；尾页可访问但文件 read 仍以逻辑 EOF 为界，尾部写不扩展文件。

本阶段不支持 MAP_SHARED|MAP_ANONYMOUS、只读 ext4/proc 的共享页缓存、copy-up、磁盘写回、msync、MAP_SHARED_VALIDATE、动态 EOF 撤销、共享映射写入的完整 timestamp/dirty accounting、多 hart 并发。原有未知 flags 拒绝策略也不是 Linux 对所有 MAP_SHARED flags 的完整行为。LA 仅编译公共机制，用户/PCI 路径仍未实现，已知 NX XFAIL 不改变。

## 回收与验证原则

这些页属于既有堆预留范围，所以不改变 FramePool 逐程序 free-frame 守恒口径；canonical 缓存的堆消耗、payload 配额与 inode 生命周期一致。不能把它从账本中豁免：保留逐程序 frame/task 检查，最终 root namespace Drop 的完整 HeapStats 必须恢复，包括 allocator 对齐消耗与 Rc 控制块。映射被 unmap 但 inode 仍 linked 时，缓存允许继续存在并持续收费。

验证包括自有真实 RV 用户双进程/别名/fd IO/private 对照、权限升级失败、整页 EOF SIGBUS、unlink/close/重建身份、部分 unmap、最后 lease 的长度锁释放；kernel probe 注入 map/unmap table OOM 并比较原物理映射，核对 fork shared physical identity 与 fd 字节；宿主检查配额转换失败、尾页、guard 克隆及回收。再运行同六项原始 LTP，报告真实框架停点，不用自测或 exit0 替代 LTP 主体判定。
