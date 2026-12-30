# 定位文件IO（2026-11-24）

raw RV64 pread64=67、pwrite64=68沿已有FileRequest/Family内核root服务，不在trap内读取后端或持用户借用。显式offset为signed64，FD为int-width，count有界合法短传输（单次最多4096B）。目标是独立位置IO与共享description.offset的隔离，不以临时lseek/恢复模拟。

## 选择、所有权与事务边界

pread直接把显式offset交给已有FileSystem::read_at，pwrite复用write_file增加Option<u64>位置参数。None保留read/write/writev原共享游标推进规则，Some只决定本次IO的位置，成功/失败均不写description.offset。因此dup/fork看到相同原游标，文件实际字节仍由原VFS backing共享。不会为了IO另开FD或分配新文件描述，也不会改变NOFILE。只增定位读分支，避免这轮改写原顺序read的行为。

FD表RefMut在另一次描述符操作前结束，Node克隆只延长后端句柄生命；write_file持描述借用期间，后端不重入FD表。单hart/SIE=0、用户mm已冻结，所有RefCell/用户拷贝借用在恢复U前结束；此约定不代表SMP锁。没有新增unsafe或修改汇编/上下文。

读先按实际可读长度校验整个有界输出、后端读、copyout，最后返回实际字节；写先完整copyin至固定scratch，再调用write_at，输入fault不修改文件。这里采用预检后整段返回，未模拟Linux对每一种部分页fault可能出现的短前缀。EOF/零长不碰buf；不承诺对极端非法地址和多个同时错误的完整Linux优先级。

## ABI与边界

负offset先于fd lookup返回EINVAL（核对Linux ksys_pread64/pwrite64）；无效FD EBADF。管道/控制台不具备定位能力，先返回ESPIPE，不读写管道或产生SIGPIPE，包含错误方向/零count；普通Node再检查访问模式（只写FD的pread/只读FD的pwrite EBADF），目录读EISDIR。count超过SSIZE_MAX、offset+请求count越过signed64上界均EINVAL，检查在短传输/EOF之前；其他backend配额/只读/IO错误沿既有fs_error。

pwrite的O_APPEND采用man-pages记录的Linux行为：实际写EOF，即使给了显式offset，也不改变共享f_pos。这不同于POSIX要求忽略O_APPEND的行为，不能用规范混淆解释；普通write仍按append更新游标。只有单hart非抢占后端调用期间能保证EOF选位/写入不被另一次文件操作穿插。

适用当前Disk只读普通文件、RAM可写普通文件及既有虚拟read_at节点。没有设备定位IO/O_DIRECT、preadv/pwritev/RWF、完整RLIMIT_FSIZE/SIGXFSZ；没有扩展磁盘写或mount语义。LoongArch仅公共模块/默认构建回归，无LA用户/PCI新结果。

## 验证范围

[阶段记录](../stages/2026-11-24-positioned-io.md)保留原LTP八ELF全部因67/68缺失的baseline；自有positioned.c核对字节、dup/fork共享游标不变、稀疏零洞、append、原磁盘读、错误无副作用、跨页预检与短IO，相关旧write/writev/shared/FD/pipe回归另列。probe不是官方程序；原始pread/pwrite ELF与库不改写，最终逐项观察不冒充官网LTP分数。

mount审查：原basic请求/dev/vda2+vfat，既有ext4读取/RAM overlay不足以满足；本轮保留mount/umount失败，不空返成功。

后续定位向量扩展已另见[设计](positioned-vector-io.md)；本页“无preadv/pwritev”描述标量阶段当时边界，当前69/70能力及证据按扩展阶段记录，不将两阶段测试混作同一快照。

## 2026-12-30 Linux 语义对齐更新

后期性能优化（Phase 34）已将 `dispatch_fast_io` 中的标量 `pread64(67)`/`pwrite64(68)` 扩展到多页（`<= 1 MiB`）且按页边界返回已拷贝前缀，但慢路径 `positioned_io` 与 `write_file` 仍遗留 4096 B 截断及 `check_writable` 预检，导致快慢路径语义分裂并与旧版 `tests/user/positioned.c` 冲突。现已统一对齐 Linux 规范：
- `positioned_io` 常规文件读直接委托 `read_file`，`write_file` 将 `SYS_PWRITE64(68)` 纳入 `scalar_write`；
- 快慢路径（`contest` 与 `contest,serial-dispatch`）均支持 `MAX_RW_COUNT` 多页传输、在跨越 `PROT_NONE`/未映射页边界时返回已成功传输的前缀字节数，仅当第 0 字节即缺页时返回 `-EFAULT`，并始终保持 `description.offset` 不变；
- 同步更新 `tests/user/positioned.c` 与 `scripts/check-positioned-probe.py` 校验上述 Linux 语义。
