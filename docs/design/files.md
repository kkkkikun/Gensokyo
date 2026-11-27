# 描述符、共享打开描述与只读路径

2026-11-26，设备节点的 stat 与无文件长度限制的字符设备 I/O 见 [内存字符设备设计](memory-devices.md)。

2026-11-25 [描述符复制回归](../stages/2026-11-25-fd-dup.md) 已覆盖 RV64 和 LA64 实际磁盘程序。复制先增加源打开描述的引用，随后替换目标槽，失败路径保留旧目标，成功替换唯一写端后对端得到 EOF。打开描述共享游标，槽位拥有单独的 `FD_CLOEXEC`。原 LA 两套 libc 的 dup/dup2 六项各自全过。

2026-11-24后续（`readv`）：[分散向量读设计](readv.md)接通 raw `65`（共享 `f_pos` 普通/虚拟节点与阻塞管道 `pipe_io`），与 `preadv`/`pwritev` 共用 `IovSnapshot` 与 `read_node_vectors`；具体阻塞/EOF 与前缀策略见该文档与文末节。


2026-11-24后续：[定位IO](positioned-io.md)接raw67/68，显式位置不改变共享游标；pwrite复用原write_file，None仍按原write/writev推进。错误副作用、Linux append差异、有界copy/范围及原LTP证据见该设计/阶段。本页早期只读说明继续作为历史记录。


2026-11-23后续增量：[execve事务](exec.md)保留原Task与独立FD表/共享描述引用，成功关闭CLOEXEC、重置捕获信号/thread及新上下文，失败保留旧程序；PID/组/会话/NOFILE延续，父对已exec子setpgid返回EACCES。下文早期未实现边界是历史阶段记录，不替代最新设计。


2026-11-22后续：[统一节点与有界RAMFS](bounded-ramfs.md)、[可写文件syscall](writable-files.md)已经实现并验证开发feature的真实用户链。本页的只读/未实现说明保留为原阶段历史；默认contest仍为只读，不能据新增开发feature声称root或跨程序持久可写。

2026-11-20后续：[真实元数据/目录](file-metadata.md)已接fstat/newfstatat/getdents64及不透明共享cookie；本页“stat/getdents未实现”保留为FD阶段历史边界。当前新增验证以该模块实际结果为准，不把历史17/32或新宿主通过提前改为官方新计数。

2026-11-20。本阶段接入真实FD与磁盘读取，下一阶段仍须可写VFS、stat/目录读取、exec和pipe，整体提交目标不缩减为只读。当前实现未以返回常量或测试名特判补接口；最终支持数以服务器逐项矩阵为准。

## 对象与选择

`kernel/src/fd.rs` 的 OpenFiles 是 fallible 预分配256槽池，每进程Table有128个描述符。Handle借用池、共享description（对象/offset/status），最后一个Handle Drop释放对象；Table Drop自然关闭所有FD。每FD另有close-on-exec标记，dup清它、fork复制它。采用借用池+有界RefCell而非Rc::new，是为避免每次open/dup的不可恢复堆分配并让池/句柄生命周期由Rust约束。池用PhantomData保持非Send/Sync；非抢占单hart S态内独占借用必须在下一操作/U进入前结束，不把RefCell说成SMP锁。

dup/dup3最低空槽/精确目标、目标替换、父子Table独立close而共享offset均是通用机制。替换前先成功取得源Handle，失败不释放目标；fork出错时临时子Table Drop回滚引用。256打开描述上限与每进程128FD分开报ENFILE/EMFILE，资源不足不是假成功。固定大小Table随Task存放在预留族Vec中；复制cwd/地址空间仍fallible，未变成trap内分配或保存内核栈。

`kernel/src/file.rs` 的Files拥有Table和cwd；Target区分输入/输出与绑定卷身份的ext4 Node/已校验绝对路径。当前只读Backend直接借用原ReadOnlyVolume，bootstrap在整个进程族期间独占持有该借用，先读ELF再借给运行器，无全局可变卷、裸生命周期转换或用户缓冲直接给设备。后续内存可写层/其他mount可以增加Target/backend，不能把readonly Node或文件名变成打分逻辑。

## 入口与安全边界

syscall将getcwd/dup/dup3/chdir/openat/close/lseek/read/write解码为拥有型FileRequest（4个原始参数）。RV trap释放活动Space借用后复制整数Context和sepc+4，回到kernel root/失效TLB/清活动指针，进程族才做文件操作/用户拷贝，然后恢复同一进程。UserEvent仍<=320字节，trap无堆分配；与yield/fork/wait共用恢复机制。write也走真实描述符解析，关闭stdout后不能继续靠固定FD1分支输出，dup到FD100可正常输出。

传统run_user自检包装保留仅stdout/stderr的console后端，其余文件请求明确ENOSYS；它不是生产文件表。原user-probe的write错误/权限和kernel gp/tp约定仍需回归。生产文件事件可成为协作切换边界，但没有S态抢占或阻塞等待队列；原绝对族预算不重置。长console输出仍合作检查截止，返回事件边界再清理，不能从中间跳过Rust借用析构。

退出/fault时先撤掉Files，关闭该进程的所有Handle，不等Zombie被wait才关闭；父子共享描述在最后一份引用后释放。族预算/错误返回时所有Task析构，pool借用保证先关闭Table再析构池；正常族结束另断言live_descriptions0。Space仍只在kernel root下回收，FS/RefCell借用从不跨U进入。

## 路径和有限ABI

用户路径最多4096字节含NUL，逐字节checked地址和页权限，不作UTF-8假设。绝对路径忽略dirfd；相对路径从真实cwd或目录FD起步。先由原ext4 lookup验证每个组件（包括`.`/`..`前必须是目录），成功后才规范化保存路径，避免把`/regular/..`先词法消除而绕过NotDirectory。目录符号链接和原reader不支持的格式仍明确拒绝；未建立通用symlink/mount跟随。

配置组启动把可执行的真实父目录作为初始cwd，普通/init和initrd保持根目录；cwd在fork时复制，子chdir不改变父。此策略来自原组脚本的目录语义，内核不识别测试程序名。默认basic夹具加入同一固定ref的原text.txt以及mnt目录，归档/盘摘要记录；早期只放ELF的矩阵仍保留，不为新文件接口伪造测试输入。

- openat目前只读普通文件/目录，记录真实node/path/status和CLOEXEC；写、create、truncate等明确EROFS，未知标志/非法访问模式拒绝。还没有可写overlay或盘写能力，不把创建/close官方用例提前算过。
- read仅普通文件，单次最多4KiB合法短读，使用内核暂存缓冲；先检查实际输出区，再读盘、写回用户，最后更新共享offset。EOF/零长度不触碰用户缓冲；拒绝/IO错误不公开暂存前缀也不推进offset。只读FD write返回EBADF；stdin收取尚未支持，明确EOPNOTSUPP，不造EOF。
- lseek普通文件支持SET/CUR/END，64位有符号偏移，负结果EINVAL、溢出EOVERFLOW，可seek过EOF；console ESPIPE，目录seek尚未支持。getcwd raw返回包括NUL的长度，短缓冲ERANGE。目录read EISDIR。
- dup3只接受CLOEXEC，old==new EINVAL；FD参数按int宽度解码，范围有界。CLONE_FILES/共享cwd等仍不支持；fork是真正独立表和cwd、共享描述。

LA当前只验证共有fd算法和构建，仍无用户态/文件syscall运行。没有stat真实元数据、getdents、fcntl、poll、可写文件、exec、pipe或LTP结论；这些是后续明确缺口。

## 当前验证状态

首轮集成run.b271479c/dirty归档 `d6b21dd5de239dd214f80dbebd332e904cf25413ddf82558358347427a2f3ced`，215宿主（含三组FD语义/上限/RAII）、双默认及RV contest Clippy、进程与64槽恢复、六进程原checker+core六项、user/nested、默认双构建通过，task/fetch/overall0。该快照尚未加入配置cwd/原text夹具和真实磁盘FD probe，不当作read/open路径已经验收。

孤儿超时证据补正：该run真实出现PROCESS-ORPHAN-VERIFIED，先getppid0再无ecall spin，在deadline51487677/observed51552305超时，之后完整process_probe完成；资源逐项恢复。旧run.c85d58a8缺这个前提检查，只有“族含子可超时”的证据，前一文档错误解释已明确纠正。

实际FD检查run.38194758/dirty `bce075e560214250725b24e61073f9e99c68df184f019484b2d9389ea5f6a58a` 的make check/contest Clippy/默认双构建和`logs/fd-probe.o05zJDks/`全部通过，task/fetch/overall0。真实read出abcdefghijklmnopqrstuvwxyz，子消耗c/d后父读e/f，独立open仍从a起；125份dup占满剩余128槽并EMFILE，关闭后复用3。还覆盖FD100输出、EFAULT不改offset、非法seek/EOF、相对dirfd、文件的dot/dotdot拒绝及局部cwd/close。frames260963→260963/live0/HeapStats相等。不是官方新增项。

最终run.2cd01048/dirty `ab2e8e0446a07c6e38b39b5cca29747b19e3846f5d25c4b45a047d42907c7cf9`，固定镜像/工具链/8CPU16GiB/smp1不变，`make check`（215宿主+双默认Clippy）、RV contest Clippy -D warnings、fd-probe、完整basic-baseline串行执行。FD再验通过，官方默认磁盘32项为17通过/14失败/1fault，全部运行，无超时；包括辅助共33条frame/heap/live记录独立核对全平衡。task1来自剩余真实失败，fetch0，不把它当全绿。

最终RV kernel SHA `bdc413e64f6acf2e30faf903c093c2f4eb2c92b01ce70a70b6115eaaa2910c7c`，LA `9998ddf2c21e51d92d72bc03a6ca62c3fea0a52bf84ddec450911177f6fead40`；同一RV二进制用于FD与basic。FD盘SHA `3a6d4718160483faf7a9257ca3d024a2c3ffee3fcf079a5808e701f84535f307`，basic盘 `903ee4e82448df796825c264d75f0319dbc178d8bf0c33573ac211af3981298f`，均实测未改写。原text.txt SHA `e1b4f9cb4864be469706f8ceb7b4a5e46b579e691da532fa702d35655df11ce8`，open/read的实际串口含完整原两行。新夹具是补上官方原文件，不把与旧盘不同的输入冒称同盘性能对比。

忽略证据为`logs/remote/run.2cd01048/logs/fd-probe.TbJ0LwMl/`、`logs/basic-baseline.bJMN97tI/`和commander-audit.json；原源码归档在服务器保留。215/3库测、进程/整数/user/nested等证据范围按上述不同快照分列，不称所有检查来自同一归档。本阶段未重复完整46/2 smoke或过滤新源树全构建；未修改其输入/依赖选择，候选仍须最终交付检查，已知LA NX XFAIL保留。没有LTP/LA用户态/平台预编译资产或分数结论。

Codex自主设计、实现、审查与验证、文档定稿；前置框架涉及MiniMax。未暂存/commit/push，开发者独立掌握程度未验证。提交草案仅覆盖本逻辑阶段，不能代替既有大diff的授权：

```text
feat(fs): share open descriptions across process descriptor tables

Use bounded, fallibly allocated open-file pools and RAII handles. Share
offsets/status across dup and fork while preserving per-process close/cwd.
Dispatch owned file events after kernel-root restoration; add readonly
openat/read/seek, dup3 and cwd semantics with explicit mutation failures.
Start configured programs in their real directory and include upstream
file fixtures. Correct the orphan-timeout probe's missing parent-exit proof.

Validation: 215 host tests, dual default/RV contest Clippy and builds;
real disk FD lifecycle/error/capacity probe, 17/32 configured basic passes,
14 failures and one user fault retained, all 33 resource records balanced.
Earlier integration also passed process/core, 64-slot/SP0 and user/nested.
No writable FS/stat/getdents/exec/pipe, LTP, LA user or platform claim;
full smoke/filtered delivery not repeated in this phase. Codex designed,
implemented, reviewed, tested and wrote docs; earlier framework used MiniMax.
```

## 2026-11-24 定位向量 IO

定位向量扩展见[设计](positioned-vector-io.md)：最多1024记录，读取snapshot后逐向量有界copyout，写先表/总长校验再复用write_file；后续fault保留已完成前缀，共享f_pos不变。

## 2026-11-24 分散向量读（readv）

`SYS_READV=65` 扩展见[readv 设计](readv.md)：沿 `FileRequest` 接通普通/虚拟节点与阻塞管道；管道路径先零堆分配校验表与 `peek`，有数据后再冻结 `IovSnapshot` 防输出别名、首次 fault 无消耗、`pipe.discard(copied)` 保留后续前缀；普通节点同步按实际 `copied` 推进共享 `description.offset`。

## 2026-11-24 FAT32 挂载

运行时文件系统支持 FAT32 只读卷。与 ext4 和 RAM 节点一起由命名空间分配身份，存活的打开描述和 cwd 阻止普通卸载。[设计](vfat-mount.md)
