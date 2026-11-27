# 有界 RAMFS 与统一 VFS 节点

2026-11-27，`RootState::new` 对 `PageSource::Frames(..)` 启动期 RAMFS 启用 `8 MiB` 总数据配额与 `4 MiB` 单文件上限（节点上限维持 `256`），使原盘 `iozone` `4 MiB` 自动测量可实际完成且不占用固定内核堆；`PageSource::Heap` 夹具继续沿用 `512 KiB` / `128 KiB` 默认上限。[Phase 3a 阶段记录](../stages/2026-11-27-boot-ramfs-quota-iozone.md)

2026-11-26，实际内核挂载采用由 `FramePool` 分配的分页载荷。常规 FD I/O 与共享映射引用同一页，quota 与 `st_blocks` 使用整页容量。页的拥有权穿过打开句柄和 mmap lease，最后持有者释放时归还帧。显式预分配与逻辑 EOF 分开。每族日志列出真实空闲帧与 RAMFS 保留帧，整个命名空间结束后核对纯空闲帧和堆。下文早期连续缓冲和首次 mmap 转换记录对应历史阶段。[设计与证据](../stages/2026-11-26-ramfs-frames.md)

2026-11-25，`statfs` 和 `fstatfs` 通过节点所有者报告 RAMFS 配额和只读 ext4 几何。RAM 统计按已计费容量，包含 unlink 后存活节点与 KEEP_SIZE 预留。总可用空间独立于单文件上限。[设计边界与证据](../stages/2026-11-25-statfs.md)

2026-11-25，RAM 文件预分配把已计费容量和逻辑 EOF 分开。mode 0 可延长文件，KEEP_SIZE 只增加已拥有的容量。失败保留旧数据与配额，映射转换保持显式预留但不向用户暴露 EOF 后的整页。[阶段与限制](../stages/2026-11-25-fallocate.md)

2026-11-22。问题是原 FD 接口把句柄固定为 ext4 inode，且 ArceOS 原 RAMFS 的扩容、Arc/BTreeMap 分配不返回 OOM。直接开放给用户 syscall 会把可控长度变成内核 abort 风险。本阶段建立可写后端和挂载边界，默认比赛入口仍只读；尚未增加 mkdir/open-create/write/unlink syscall，也没有新增 basic/LTP 通过数。

## 选择与边界

保留原发布包作为可信输入的对照，在 `kernel/src/fs/ramfs.rs` 明确标注文件字节行为来自 axfs_ramfs 0.1.2、作者与 Apache-2.0 选项。本项目适配使用 Rc/Weak、Cell/RefCell、可失败 Vec/Rc 分配、显式配额与稳定元数据；原 vendor 包不修改。没有整体引入 ArceOS 调度器、页表或全局文件系统。

选择内存后端是为了先打通一般文件与目录语义，避免此时引入 ext4 journal/C FFI 的复杂度。它不能提供磁盘持久性、写原测试盘或 MAP_SHARED。全盘可写 ext4 和 root overlay 是后续独立选择；本阶段的 `/tmp` 是显式挂载接口与探针场景，未在默认程序装载链中实际挂载。

Rc 句柄与配额对象表达所有权：目录持有子节点强引用，子节点只持父节点 Weak，打开文件可在 unlink 后继续读写；重建同名对象获得不同 inode，旧对象 nlink=0，最后句柄释放才返还节点/数据容量。禁止环引用和跨卷句柄重解释。不支持硬链接、rename、符号链接；删除目录的存活句柄不保证完整 Linux cwd/dentry 语义，父节点销毁后其 `..` 可能 NotFound。接入用户路径前应明确处理或拒绝该范围。

## 不变量与失败路径

- 默认上限为 64 个存活节点（含根和未关闭的已删除节点）、512KiB 文件 Vec 容量、单文件 128KiB；可配置但受硬上限约束。目录/名称元数据分配也可失败并受节点/名称数限制，但文件容量配额不声称覆盖整个堆，更不覆盖扩容时短暂的新旧双缓冲。
- 扩容先校验长度和配额，准备新缓冲，检查实际 capacity，再提交；分配/配额失败保留原字节、长度与容量账本。缩短文件保留容量收费，重新增长部分清零。读取先比较 EOF，再窄化偏移；写入 checked_add，不允许整数回绕或越界切片。
- 节点先计费再 `Rc::try_new`，失败时 Node Drop 退还同一笔账；inode 单调且不复用，失败可以消耗编号。释放逐节点退账。没有新 unsafe；库对象 !Send/!Sync，要求 sole hart、SIE=0、kernel root 且无活动用户内存借用，不承诺 SMP 安全。
- 元数据反映实际 inode、mode、nlink、文件长度和调用方提供的时间；内存文件无磁盘扇区，blocks=0。没有伪造宿主时间。匿名设备 minor 下半区保留给磁盘卷、上半区给内存卷，耗尽返回错误，避免跨后端 dev/inode 碰撞。

`kernel/src/fs/vfs.rs` 的 Node 显式区分 Disk 与 Memory。FileSystem 提供读/元数据/目录及可写接口；默认写返回 ReadOnly。ReadOnlyVolume/Namespace 保留原卷身份检查。FD dup/fork 仍共享原 open description 与偏移；Node Clone 仅增加引用，不复制文件字节。read、SEEK_END、解释器读取和文件私有 mmap 在操作边界读真实 metadata，不能缓存可变文件旧长度。

RamMount 独占借用 lower，拥有一处规范的非根目录挂载。路径按组件解析，先检查目录类型再处理 `.`/`..`；不能把 `/regular/../x` 简化后接受。跨挂载 `..` 返回外层，create/remove 在完整父解析后才能规范化外层路径。挂载点即使不在 lower 中也已存在，重复创建返回 AlreadyExists，删除挂载点 Busy，删除其祖先目录 DirectoryNotEmpty。目录枚举按真实父节点身份附加挂载项，别名不漏项；挂载根的 `..` inode 来自外层父节点。

接口只收有界绝对字节路径（4096B、32 组件、名称255B），不持有用户引用。mutation 后端当前拒绝尾随 `/`，不是完整 Linux pathname frontend；权限/umask、open flags、短写/用户 EFAULT、exec 和共享映射尚未接入。统一 FsError 仍沿用 ext4_ro 定义，后续可独立迁出，当前不为重命名扩大改动。

## 双架构与验收

后端是共同 safe Rust，RV/LA 都构建并在实际内核固定 2MiB 堆上执行 feature `ramfs-probe`。该 feature 同时启用原包对照；默认 contest 不启用原 RAMFS 依赖。探针比较整个 HeapStats 前后相等，覆盖实际字节、配额、open-unlink、偏移溢出，以及超过堆容量的 8MiB fallible 申请。最终探针先写 `keep`，失败后再核对长度、字节和账本保留；这证明此分配失败路径，不是物理内存耗尽或所有元数据分配点的故障注入。

LA 仍只有内核构建/探针，用户态与 PCI 装载未实现，不能据共同后端成功记为 LA basic 通过。默认只读回归和具体快照见阶段记录。

挂载生命周期需要独立于程序族：后续若跨程序保留 RAM 文件，须由套件/命名空间持有，区分持久 FS 内存与任务泄漏；不能每个程序重建临时盘假装文件持久，也不能对持有的 FS 数据宣称已回收。接下来先接一般可写文件 syscall 与真实用户探针，保留只读 lower，并在扩大根目录策略前复审路径/FD错误与回收。
