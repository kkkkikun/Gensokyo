# 真实 inode 元数据与目录游标

2026-11-20。补上fstat/newfstatat/getdents64，使文件接口从能读字节推进到可被libc和真实目录程序查询；不以输出几个字段或默认全零代替磁盘元数据。本阶段仍不是可写VFS、完整Linux目录错误语义或平台资产验收。

## 数据来源和ABI

已直接读取Linux v6.12的asm-generic/stat.h、kdev_t.h、ext4.h、ext4/inode.c、fs/readdir.c，核对RV64 stat的128字节、19字节dirent64名称偏移/8字节记录对齐、设备编码与ext4字段规则。下载原件仅在忽略logs目录，来源及SHA见references.md；不复制GPL内核实现或新增依赖，独立以Rust字节解析/序列化。

`fs/metadata.rs`集中无指针的Metadata/Timestamp、stat/dirent编码；所有padding显式清零，不把主机结构强转为用户ABI。检查size/blocks能用有符号64位表示、block_size与纳秒范围，不能截断溢出字段假装成功。设备号来自真实挂载卷唯一ID分配的匿名major0/minor，以Linux编码输出；它不是硬件设备号测量，minor不能编码时报EOVERFLOW。

`ext4_ro::Inode`保留独立的metadata解析结果，`ReadOnlyVolume::metadata`先验证Node所属卷再重读真实inode。磁盘mode、nlink、UID/GID高低字、size、实际i_blocks和atime/mtime/ctime均来自盘；不按文件长度ceil伪造稀疏文件分配扇区，也不把当前时间填进磁盘时间。

额外元数据仅解释Linux creator的格式。128字节inode没有extra字段，较大inode只在i_extra_isize实际覆盖相应字段时读取；超过inode/无效纳秒明确拒绝stat，未声明尾部可为xattr等，不据尾字节任意解释。秒先按有符号32位扩展，再加额外2位epoch，纳秒来自其余30位；负秒与2038之后按盘中编码保留。huge_file特性决定高16位i_blocks是否有效，HUGE_FILE inode标志决定计数单位是4KiB块还是512B扇区；不一致标志拒绝，不猜单位。单纯内容读取不会因不支持的额外metadata被虚构阻断，调用stat时才明确报错。

同时纠正旧size解析：当前未接受LARGEDIR特性，只有普通文件合并高size字；普通目录用低字，不将保留/旧用途字段当作超大目录长度。共有helper供内容与metadata两条路径使用，避免彼此返回不同size。

## 对象、生命周期和错误路径

新调用仍是4参数的拥有型File事件：释放trap独占Space借用、恢复kernel root/清活动指针后，在进程族的Files里处理。用户输出区逐条或整结构检查，复制结束前无用户Rust引用；没有新增unsafe/汇编或跨U的FS借用。

fstat由实际FD目标取metadata；newfstatat从真实dirfd/cwd解析，不改变文件偏移。当前接受普通路径和NOFOLLOW/NO_AUTOMOUNT标志子集，符号链接仍由原reader明确拒绝，AT_EMPTY_PATH等尚未实现。错误FD、错误地址、磁盘/格式/溢出错误保留。console是本内核的匿名字符对象，报告其固定对象属性（inode1、mode字符0666、无数据块、软件启动epoch），不宣称Linux ttyS0/硬件设备rdev或伪装磁盘inode。

getdents64调用原目录解析器，保留真实`.`/`..`、inode、名字与类型；ext4 file_type映射到不同数值的Linux DT_*。没有为测例补造名字。目录只读且顺序稳定，打开描述的offset是下一个真实条目索引的**不透明cookie**，不是目录文件字节偏移；dup/fork共用它，独立open从头开始。lseek SET/CUR可定位此cookie，目录END拒绝，EOF不触碰用户缓冲。

每调用最多编码/返回4KiB，记录8字节对齐，不能放下第一条则EINVAL且不推进。先前已完整复制的记录逐条更新共享cookie；之后遇坏用户页返回成功前缀，下次从未复制记录继续，不能把已交付记录重放。第一条地址错误则EFAULT/游标不变。每条记录的padding与NUL归零；未承诺重现Linux在失败的半条记录中可能留下的字节，错误调用中的未交付记录内容不可作成功证据。

目录解析先对完整受限目录验证，坏格式/I/O不会当作EOF；目前每次读取全部目录（原16块上限）后按cookie编码，CPU/I/O成本随目录大小增长，没有可写目录变更下的游标一致性或大型HTree遍历保证。以后加入可写VFS需设计变更/删除与cookie规则，不能直接套用不可变目录假设。

LA仅共有格式/编码算法宿主验证和构建，未声称LA文件syscall实跑。无可写文件、ACL/权限体系、完整statx/链接/挂载、exec/pipe/mmap、LTP或平台分数结论。

## 验证状态和保留失败

首轮run.c8e59f0a/dirty归档 `0d7569e9562e847cd2a9b578f64a54144a2df20c6b93a7c752fea3a2f96e895a` 的220宿主及双默认/contest Clippy已通过，随后真实probe退出99、整轮task1。debugfs日志明确拒绝mtime @-1，盘上仍是创建时间；atime/ctime、高UID/GID、稀疏16扇区正确，不能据宿主通过就接受实跑。修正夹具为可接受正数@4294967295写低字，再清扩展epoch表示-1；启动QEMU前独立检查debugfs原始时间字/扇区，避免测试输入失败被当内核Bug。失败日志与源码快照保留，未以改预期值掩盖。

最终run.6385fe8a/dirty归档 `cb418c5d5e46914421df094511a9af34a5baa7607d7f59e3a8f3caef8b01b421`：metadata probe、原FD probe通过，默认同机32项为19通过/12失败/1fault（全部执行、无超时）。task1只因剩余真实失败，fetch0。固定镜像digest/工具链、8CPU16GiB/smp1、非特权/无网络不变。修改只在夹具和观察脚本，最终RV二进制与前述已check/Clippy的失败轮完全相同，未重复无变化的220宿主检查；各归档分开记。

`logs/metadata-probe.CxJP986d/`真实128字节输出与debugfs inode15对照：mode0100640、nlink3（实际三条硬链接）、uid65537/gid131074、size12288而16个512B扇区（数据第1/3块，逻辑中块为洞）；atime2147483649+444444444ns、mtime-1+0ns、ctime2147483647+999999999ns，padding逐段为0。另验console类型、statat完整一致、stat不改offset/坏地址。目录probe通过类型/对齐/NUL/padding、dup/fork共享cookie、独立open、rewind、EOF、短缓冲/首条fault不改游标和跨页成功前缀；其frame260962→260962/live0/HeapStats相等。

Codex另用独立PowerShell解码原始128字节、核对32项/19通过的原checker+unknown0、全部33条资源记录平衡。六个相关Rust文件与格式化归档逐字节相同，确认验证后无实现漂移，审查摘要保留同run的commander-audit.json。最终RV SHA `d5f8721de1ff5b2f5cd255ee96b0247edb08010258ce61801fec60ac61fcc185`，LA `611d76d64f2bdb9df08edb2609b84e012f6087cb8fb02d1acf5242e1903113e9`；basic盘SHA `62e19793c4749136ecb9b6d3f3508b08cc236e9b5b6a0066bffa034251f388c3`前后不变。完整原日志在`logs/remote/run.6385fe8a/`，源码快照保留服务器，不入Git。

这不证明所有ext4变体、任意大目录/变化目录、真实huge文件IO、完整Linux错误路径或平台得分；huge单位/高UID与128字节inode/坏extra边界另属宿主构造测试。没有重复无关全smoke/过滤交付/LA用户或LTP，已知LA NX XFAIL保留。当前新增通过只为fstat/getdents，真实19项矩阵见../basic-baseline.md。

Codex直接源审/实现/服务器验证和文档定稿；前置框架涉及MiniMax。没有暂存、提交或恢复AgentHub，开发者独立掌握程度未验证。提交草案（仅本逻辑阶段）：

```text
feat(fs): expose real inode metadata and shared directory cookies

Parse Linux ext4 IDs, link counts, allocation sectors and extended times;
respect inode extra-size and regular-file high-size semantics. Encode the
RV64 stat and aligned dirent64 ABI with zero padding. Add fstat/statat and
directory reads after kernel-root restoration; share opaque seek cookies
across dup/fork and return copied prefixes on later user-buffer faults.

Validation: 220 host tests and dual default/RV contest Clippy; real debugfs
metadata comparison, signed/2038 timestamps, sparse sectors, complete wire
and directory ownership/fault probes; FD regression and default dual build.
Configured basic: 19 pass, 12 fail, 1 user fault, all 32 run; 33 balanced
resource records. Corrected and retained a debugfs negative-time fixture
failure. No writable VFS, complete stat/link/HTree ABI, LA user, LTP or score
claim; full smoke/filtered delivery not repeated. Codex implemented,
reviewed, tested and documented; earlier framework involved MiniMax.
```
