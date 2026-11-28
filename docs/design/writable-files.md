# 可写文件 syscall 的第一条用户链

2026-11-26，`utimensat` 支持相对路径和描述符，RAM inode 按 `UTIME_NOW`、`UTIME_OMIT` 或显式纳秒时间更新，并使用现有 boot-relative 时钟记录 ctime。两项 OMIT 直接成功，普通下层文件仍只读。`renameat` 和 `renameat2` 的 0 及 `RENAME_NOREPLACE` 在 RAM 层移动目录项，保留已打开句柄及 inode 身份。移走目录时更新 `..`，禁止移入自身后代，替换对象由最后一个句柄释放，跨挂载返回 `EXDEV`。被改名的已有 cwd/dirfd 仍受下文的路径身份复核限制。[原盘阶段记录](../stages/2026-11-26-busybox-lua.md)

2026-11-25，RAM 文件与目录实现 `fsync` / `fdatasync`。文件写入和共享映射更新同一份 inode，无待刷写的持久层。VFS 只在有回调的后端确认完成，FD 游标及 inode 生命周期沿用既有机制。[阶段](../stages/2026-11-25-file-sync.md)

2026-11-25，按路径的 `truncate(45)` 已接入 RV64/LA64。复用当前目录与路径校验，在 inode 上调用原 `FileSystem::truncate`，由后端检查只读、大小和映射状态，保留所有已打开游标。早期单架构与挂载范围为历史。[设计与证据](../stages/2026-11-25-path-truncate.md)

2026-11-22。前置是 [有界 RAMFS/VFS](bounded-ramfs.md)。本阶段让真实用户程序使用一般创建、读写、追加、截断与删除接口，不通过返回常量或测试名判定结果。默认 contest 仍借用只读 ext4 namespace；`contest,writable-tmp` 是显式开发策略，给每个**程序族**一处 `/tmp` RAM 挂载。父子进程共享它，整个族退出、关闭所有 FD/cwd 后释放。它不声称跨两个独立程序持久，也没有写测试磁盘或提供 root overlay。

## 实现与约定

`syscall.rs` 将 mkdirat(34)、unlinkat(35)、ftruncate(46)、umask(166) 纳入已有 FileRequest/kernel-root 事件；openat(56)、read(63)、write(64)、writev(66) 在 file.rs 按统一 VFS 后端处理。仍是非抢占 S 模式、单 hart，用户地址空间失活、TLB 清理后操作，trap 不分配，不新增 unsafe 或保存内核调用栈。four-argument FileRequest 足够这些接口；mmap 继续使用独立六参数事件。

open 支持 RDONLY/WRONLY/RDWR、CREAT/EXCL/TRUNC/APPEND、DIRECTORY/NOFOLLOW/CLOEXEC 与已有 LARGEFILE/NONBLOCK 标志。未知位和 access-mode=3 拒绝；当前明确不支持只读 TRUNC、CREAT|DIRECTORY、O_PATH/O_TMPFILE、符号链接等范围。读只写 FD 返回 EBADF，写只读 FD 返回 EBADF，写目录拒绝；只读 lower 不因 transport 可写而放行。文件私有 mmap 要求可读 FD，写只读/共享映射原有限制继续成立。尚无完整 DAC/ACL：现有任务均 UID0，执行检查仍要求 regular 文件有 execute 位。

创建 mode 应用调用方 umask（初始0022，只保留低0777掩码，fork复制但后续修改各自独立），文件/目录本体元数据由后端生成。mkdir 接受尾随 `/`；unlink 先完整 lookup 再处理尾斜杠和 AT_REMOVEDIR，保持 `/regular/` 类型错误与非空目录错误。后端对删除 `.`/`..` 等仍有明确有限错误行为，不宣称覆盖完整 Linux pathname errno 优先级。

OpenFiles 是 fallible 预分配槽池、Table 是固定槽数组。新增 `check_open_capacity` 在路径修改前检查 EMFILE/ENFILE；规范描述符路径分配在 create/truncate 前完成。其后到实际 open 不调度、不重入 FD、不把 pool 交给后端，open 本身无分配，所以失败不能悄悄创建文件或截断原文件。这个契约依赖当前封闭调用路径，不是可并发 reservation API；未来可抢占/多核必须改成真正预留槽位。

普通文件 `write(64)` 使用单页内核缓冲循环写入，单次调用按 `MAX_RW_COUNT` 和后端配额限制。按用户页边界拷贝，后续访问故障或后端错误返回已提交的前缀，成功前缀推进共享打开描述符的偏移。首个错误无写入，零长度忽略数据地址。追加起点取本次调用入口的实际 EOF，整个传输在现有单核、非抢占的内核根页表边界内完成。向量及定位写入保留原 4 KiB 短传输边界。向量请求先校验最多 1024 个描述符和总长度，随后逐向量处理。用户态暂停且后端不写用户内存，iovec 表在两遍读取之间保持稳定。

普通磁盘文件和 RAMFS 文件的 `read(63)` 以一页大小的内核缓冲循环传输，按 `MAX_RW_COUNT` 和 EOF 限制总长度。每段拷贝在用户页边界内，先校验目标页再读取后端。首段故障返回错误，后续故障返回已交付前缀并推进共享偏移。较长传输在每段检查组看门狗，保留单核非抢占边界。虚拟文件、字符设备、管道、socket、定位及向量读取沿用原语义。 [Phase 3g 阶段记录](../stages/2026-11-27-large-read-lmbench.md)

`sendfile(71)` 从普通文件分块读入同样大小的缓冲，支持可写普通文件、管道、已连接流套接字、控制台及 `/dev/null`、`/dev/zero` 输出。输入偏移由打开描述符或 LP64 `off_t *` 提供，显式偏移在首笔输出前验证可读写。偏移只按输出实际接收字节推进，普通文件输出通过 VFS 更新自己的游标，`O_APPEND` 返回 `EINVAL`。流背压有进度时返回前缀，零进度时由 `O_NONBLOCK` 或已有 `FileWaiting` 续体决定返回 `EAGAIN` 或等待，断开复用 `SIGPIPE` 交付。RV64 与 LA64 共用分发和后端，使用有界内核拷贝。 [Phase 3f 阶段记录](../stages/2026-11-27-large-write-sendfile.md)

ftruncate 校验可写 FD 与非负长度，后端负责真实缩短/补零、配额与可失败扩容；不修改共享 offset。新 size 在 read、SEEK_END、fstat、私有 mmap 等操作边界重新读取。新旧文件句柄不能仅靠名称相同被混用：unlink 后老 FD 保留原节点，新建同名有新 inode，最后引用释放才退还配额。

## cwd/dirfd 的受限身份语义

先前只读实现用已验证路径字符串拼相对名。可写目录出现后，这会把“被删除目录的旧句柄”带到同名新 inode，不能沿用。现在初始 cwd/chdir/fork 都保留 Node，dirfd 本就持 Node；每次相对解析先用路径核对 `(dev,inode)` 身份，失联或已替换返回 ENOENT，getcwd 同样拒绝已失联路径。绝对路径仍可用于逃离失联 cwd。

这是明确的有界实现，**不是完整 detached dentry 路径遍历**：Linux 对部分已删除 cwd/dirfd 的 `..` 等行为更丰富，本阶段选择拒绝，避免重定向到无关文件。没有 rename、硬链接和完整目录持久引用机制，未来扩大范围需引入真正的目录项/挂载父引用。用户探针专门删除并重建 cwd/dirfd 同名目录，核验不会向新 inode 创建文件。

## 用户探针与后续

`tests/user/writable.c` 是自有 raw-ABI 用户探针，脚本生成普通 ELF/真实 ext4 输入，用独立 feature 内核运行。检查真实字节、stat mode/nlink、父子共享追加与偏移、独立 umask、EXCL/TRUNC、只读拒绝、writev前缀、EFAULT/EMFILE/尺寸错误保留、open-unlink与同名重建、最后全部任务/页/堆回收。磁盘运行前后 SHA 相同；串口必须包含断言标记、实际 exit0、unknown0、子进程回收、完全资源平衡与正常关机。不是官方 basic 或 LTP，通过不记分。

共同后端继续支持 RV/LA 编译；真实用户 syscall 探针只有 RV，LA 用户/PCI 链未完成。后续面向 basic 的一般 root 可写策略必须把 namespace/RAM 状态移到跨程序持有层，并单列 FS 持有量与任务泄漏；不能简单把本开发 feature 设为默认、悄悄重置每个程序的数据。随后继续 exec/pipe、早期少量原始 LTP 和 LA 用户执行链。

另一个明确限制：当前开发挂载初始化时间为软件 epoch 的 Timestamp::default，尚未向每个文件事件接入时钟推进；探针没有把它说成真实 RTC 时间或验证 POSIX 时间戳更新。目录 cookie 仍是有界枚举索引，并发修改下的完整 Linux readdir 语义也未声称支持。
