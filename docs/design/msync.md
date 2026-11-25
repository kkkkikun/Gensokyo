# RAM 共享映射的 msync

LA 原 core 的四个 getpid01/getppid01 ELF 在结果区清理时，各自调用一次 `msync(start, 4096, MS_SYNC)`。审计确认当时的第一页属于 RAM inode 的共享映射。样本地址不同，分派不依赖地址、进程名或测例名。

RV/LA 的 asm-generic 227 通过 MemoryRequest 送至已停用户态的内核根。flags 按 int 宽度解码，按 Linux v6.12 mm/msync.c 拒绝未知位及 ASYNC/SYNC 同置。start 必须页对齐。校验前两者后零长度成功，非零长度向 4 KiB 页取整。溢出、越用户窗和未映射空洞返回 ENOMEM。

VM 从普通页和 heap 页的拥有记录计数，范围内记录数必须与页数吻合。空间现有事务保证一页至多一个记录。相比逐地址找页，存量扫描是有界的，对长且稀疏的参数不会逐页遍历。PROT_NONE 和整页 EOF 保留仍有所有权记录，没有硬件叶也算有效映射。VM 当前无锁页支持。

当前唯一共享后端使用 canonical RAM 文件页。用户对共享映射的写入、文件 FD IO 和 fork 后的共享别名访问同一片 RAM。msync 成功时排定先前存储的顺序，无需复制页或落盘。MS_INVALIDATE 没有独立陈旧缓存要撤销。私有映射的字节继续私有。在映射有效而 FD 已关闭或路径已删除时，实际 MappingLease 仍持有 inode。没有扩大 ext4、FAT、磁盘写入或真实持久存储的支持。

函数不分配内存，不读取用户地址、不重建 PTE、不新增 FD、引用或 unsafe。S/PLV0 的单 hart 停用户约定与 TLB 生命周期保持不变。如果未来增加带独立写回的共享后端或锁页，需要路由真实同步和失效处理。测试覆盖页取整、零长和非法 flags、空洞与溢出、PROT_NONE/EOF、共享/私有、fork、关闭和删除后的可见性。
