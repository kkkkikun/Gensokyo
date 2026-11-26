# 定位向量 IO（2026-11-24）

2026-11-25 增量。RV64/LA64 共用的 `preadv2` / `pwritev2` 接入系统调用 286、287。非负偏移复用显式位置路径，`-1` 在管道分流前转换至 readv/writev，以继承文件和流语义。有界用户内存校验和传输上限延续。当前仅接受 `flags=0`，其他值统一返回 `EOPNOTSUPP`。本页早期 v2 与 LA 局限属于此前阶段。[设计补充与双架构实证](../stages/2026-11-25-vector-v2.md)

## 目标与选择

在标量定位 IO 基础上补 RV64 raw preadv=69、pwritev=70。先用原盘 preadv01/02、pwritev01/02 两 libc 共8 ELF确认 ENOSYS 阻塞，再实现通用机制。保持原只读磁盘/RAM可写后端和共享文件描述；不以临时 seek/restore 实现定位，不扩 readv/pipe 读取、设备或挂载。

入口 kernel/src/syscall.rs FileRequest → Files::positioned_vector_io。负 offset 先于 FD lookup EINVAL，流先 ESPIPE，再对普通 Node 检查访问模式 EBADF，目录 EISDIR。RV64 pos_l=a3 是完整64位，a4 pos_h无剩余位；自有 probe 故意传非零 a4，不能误用32位拼接。依据 Linux v6.12 fs/read_write.c 的 pos_from_hilo/do_preadv/do_pwritev；独立实现，无第三方代码复制。

## 所有权、用户内存与资源

iovcnt≤1024，表为16B RV64记录，先检查表范围/所有描述与总长≤SSIZE_MAX；非零总长还校验 offset+total≤i64::MAX。零表不访问地址，零长记录不访问buf。边界在4096B合法短传输之前验证。

preadv 需要先用 try_reserve_exact 保存最多16KiB描述元组，再开始输出：用户输出地址可以覆盖原 iovec 表，不能边 copyout 边重新读取。Vec/Node/FD借用均为本次内核root服务所有，成功/错误由RAII释放，不留到U态或进程持久状态。每向量最多本次剩余4096B，实际 EOF裁剪、整段输出预检、read_at与copyout；后续向量 fault返回此前已完成字节，首个fault返回EFAULT，同一向量跨页fault不部分输出。此策略不声称匹配Linux每一种页内短拷贝。

pwritev 的用户表在单hart、U冻结/无共享mm活动、后端不写用户内存期间不会改变，因此只扫表校验，不分配描述快照；复用 write_file 的 writev 有界copyin→write_at路径，显式 Some(offset)永不更新共享f_pos。沿用Linux O_APPEND实际选EOF但不更新f_pos；后向量fault保留已写前缀。写路径第二次读取同一冻结表是避免改动旧writev的有意取舍，不适用于未来SMP/共享活动mm，需要重新审查。

持FD池 RefMut时无重入FD操作，读Node克隆后即释放FD池借用；后端/命名空间寿命覆盖整个Family。没有新FD、unsafe、汇编、页表/Context或锁约定变更。单hart非抢占后端边界保障本次向量操作不会插入其他进程文件操作；不宣称完整SMP原子性。

## 边界与验证

无 preadv2/pwritev2/RWF/O_DIRECT、readv或磁盘写新增能力；只含当前Node读/写能力。LA仅公共模块构建/Clippy，未新增用户/PCI测试；known LA NX XFAIL保留。极端多重错误优先级、Linux MAX_RW_COUNT截断及逐页fault细节仍不完整。

[阶段证据](../stages/2026-11-24-positioned-vector-io.md)区分原始基线、第一版与写快照优化后版本。自有probe从本项目positioned.c扩展：三向量含零长、alias表、前缀fault、1024空向量、非法表/总长/范围、dup/fork偏移、实际字节/稀疏洞/append/原盘、跨页与4096短传输，最后查完整namespace回收。不把自测或原LTP主体TPASS当平台分数。
