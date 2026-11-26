# 跨程序的增量 RAM 命名空间

2026-11-26，比赛入口使用同盘只读文件绑定为 musl 提供 PT_INTERP 指向的原始 libc。索引目录的显式路径查找保持真实 inode 和原盘不变。[阶段](../stages/2026-11-26-dual-candidate.md)

2026-11-22。本阶段解决上一轮 `/tmp` 只在一个程序族中存活、默认路径仍只读的问题。默认 `contest` 现在启用 `writable-root`：在任意**已解析的目录**中创建一般 RAM 文件/目录，跨程序、跨 boot-plan 测试组保留，所有程序和 namespace 最终结束后释放。原 ext4 文件始终只读，未写磁盘、未复制写入原文件、未实现 whiteout/rename/hardlink；不能称为完整 OverlayFS 或持久磁盘文件系统。

## 取舍与对象

`kernel/src/fs/overlay.rs::RootState` 只拥有一个有界 MemoryVolume 与 lower-directory shadow 索引；`RootOverlay` 临时借用它和当前 ReadOnlyNamespace。boot plan 在所有组之外拥有 RootState，disk_elf 的 FilePolicy 将同一 owner 借给每次程序族。原始 ELF 字节仍由经过验证的 ext4 reader 装载，用户文件操作和解释器读取走该次组合 namespace，没有全局可变卷、用户指针或伪造生命周期。

为什么先采用增量层：当前 basic 的共同阻塞集中在创建新文件/目录，原盘读链已经验收。该方案无需复制所有 ELF/库文件、无需 journal/C FFI，也无需在本轮引入“老 FD 与 copy-up 节点重定向”的额外所有权机制。原文件写/删除继续 EROFS，是真实限制；未来如需 copy-up，必须单独设计老/新句柄一致性、硬链接、元数据与失败事务，不能直接隐藏旧 inode 冒充完成。

lower 目录始终保留原 `(dev,inode)`。按此身份惰性建立内部 RAM 目录，只有新增子项存入其中，已有目录的别名共享相同增量。不能直接按字符串建另一棵可见目录树：那会改变已打开 cwd/dirfd 的身份，并让 `/lib` 等别名看到不同子项。内部 shadow 目录只作索引，永不作为用户可见 inode；也计入256节点配额。默认文件容量512KiB、单文件128KiB，继承有界后端的可失败分配和最后关闭回收。

查找从 root 开始逐组件验证目录类型，使用最多33项的临时 Node 栈，`..` 回退实际逻辑路径的父节点；不预先规范化 `/regular/../new`。新目录内直接读写 RAM 子项；lower 目录先查其新增子项，再委托 lower 的原 namespace 查找。绑定别名和目录所属卷由原实现检查，不从不可信 inode 号重解释句柄。

create 必须先完整解析父目录并确认目标不存在，再取得或创建 shadow；remove 只允许删除 RAM 新节点，原文件/目录保持 EROFS。失败可留下有界内部 shadow 缓存（仍计费并在最终释放），但不产生成功的用户名字或破坏原文件；不声称失败路径完全没有缓存分配。文件 bytes 的扩容事务仍由 RamFs 维护。

目录枚举合并真实 lower 项与新增项，拒绝重复名字，不隐藏原条目；新增目录的 `..` inode 在内部父目录边界换成真实 lower 父 inode。lower 目录 nlink 加上新增直接子目录数，但 size/blocks/时间不冒充已写回 ext4。RAM epoch 时间、可变目录枚举 cookie、失联cwd/dirfd受限拒绝语义沿用上一阶段；没有完整POSIX元数据/并发目录语义。

所有新增实现为 safe Rust。Rc/Cell/RefCell 仍只适用于 sole hart、SIE=0、失活用户地址空间；事件不跨 U 保存引用，原私有页表/异常入口/返回与栈约定未改变。该增量层没有引入共享物理用户页，不能据此声称 MAP_SHARED/共享线程支持。LA共同库编译通过，但 LA 用户/PCI 路径仍未实现。

## 资源验收不能再使用单程序 heap 相等

每个程序保留原 frames-before/after 与 live-task=0 检查。进程族释放 FD/cwd/Space，RootState 继续拥有命名空间数据；每次记录 RAM 存活节点、文件容量、shadow 数及完整前后 HeapStats。**这些语义配额不是精确堆归因**，元数据/容器开销和扩容瞬时双缓冲另见后端约束；不把每个程序的 heap delta 统一命名为已核实的 FS 数据，也不宣称逐程序堆已回收。

在所有组发现对象/程序缓冲均离开作用域后，显式 Drop RootState，再比较创建它之前的**完整 HeapStats**（含 free、allocations、largest_free）。失败就停止正常完成。这个生命周期门能检测最终持有/泄漏，但不能单独归因某个程序的暂时泄漏；源代码生命周期审查与每程序页/任务门共同使用。

报告器只有识别到唯一 active 标记和唯一、顺序正确、前后完全相等且 balanced=true 的最终 audit，才允许将逐程序 heap 比较递延；旧日志继续逐程序严格比较。缺失/重复/不平衡/颠倒 audit 的反例保留，不能因为有一句“namespace”就放宽检查。summary 中明确 heap_scope=namespace，而非伪造每程序完全回收。原始磁盘 SHA 仍必须前后相同。

## 验证入口

三项宿主测试覆盖跨借用保留字节/节点身份、lower不变与目录合并、真实目录别名共享新增子项。`persistent-probe.sh` 在 musl 组先执行 creator，glibc 组再执行 verifier；creator 将实际 fstat 的 dev/inode 连同非预置字节写入文件，verifier重新打开后比较同一身份/内容、执行unlink/旧FD读取，并故意留下一份RAM文件至 namespace Drop，以验证最终回收。源与实际日志相互核对，不能靠两个 exit0 判定持久性。

默认策略启用后使用 root-accept 定向门，再跑原始发布盘并使用匹配版本原 checker；源夹具、原盘与官网分数分别记录在阶段文档。没有完整 LTP 执行或 LA basic 通过结论。开发 `writable-tmp` 显式优先于增量 root，继续用于独立受限/tmp回归；非 contest 的旧单程序/扫描入口仍不自动创建 boot-plan RootState。
