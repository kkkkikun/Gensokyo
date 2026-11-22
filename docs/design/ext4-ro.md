# 有界 ext4 只读格式层：选择与验收边界

## 2026-11-19：普通文件稀疏读取已实现

问题来自32项默认磁盘基线：原clone ELF的logical block2无物理分配，旧格式层在读取魔数时就拒绝整份inode。该文件有效，不通过修改测例、强行分配零块或绕开目录选择来消除失败。现在普通文件的合法逻辑洞按零读取；后文“稀疏未实现”为此前阶段边界。

read_extents仍只解析最多4条内联depth0记录，先验证完整表：头/数量/长度、initialized标记、物理非零和FS/设备范围、逻辑排序/不重叠以及32位加法不回卷。允许逻辑间隙，但不把重叠、无序、非法物理范围或未实现格式视作洞。目录单独要求从logical0连续覆盖，在read_directory和目录extent_layout两处保持拒绝；没有放宽目录零记录/CRC尾等原约束。

locate_file_blocks仅服务普通文件，返回Some(physical)/None(hole)。它检查请求处于i_size的块范围和支持的32位逻辑域，最多映射17块（64KiB非对齐读）；空间只随请求增长，不按稀疏文件总大小分配。MAX_READ与此上限来自同一个常量。read_at对None使用本地已初始化零缓冲，只复制请求片段、按EOF裁剪；Some仍真实读设备，错误不变成零。坏元数据在写out前返回；中途I/O错误仍保留已写前缀，调用者必须丢弃Err结果。EOF/零长读沿用原行为，不是全盘完整性校验。

extent_layout的blocks仍是已初始化extent持有的块数，不能当作含洞的逻辑文件大小。全洞文件可有size>0/count0，目录不可据此伪造空内容。unwritten、深树、HTree、CRC校验、写入及FD系统调用仍未实现。现有FS入口运行在启动调用链；以后接入用户syscall需重新审查栈容量与借用，不把此次读取证明当作完整VFS。

### 独立复审与实际验证

首版以u64计算末端且允许end=2^32，核对后确认它会放过32位域回卷边界。已改u32 checked_add，补start=u32::MAX/len1临界用例。直接读取Linux v6.12的ext4_valid_extent/排序检查，仅核对规则、不复制FS实现；网页工具失败后以HTTPS取得官方原文件，SHA256 `ca997b4124cdfd81fe4124187ff00c8c0e325afa4f0b8926b40c17063dc6fd65`，留于忽略日志目录，来源见references.md。保留最初宽边界的修正过程，不冒称一开始完整。

最终同dirty归档 `c1fcea16e8467e4d11cfd479e261dff4e318dcbdec96fc6877fd822b53d8dc39`，原固定镜像/nightly、8CPU16GiB/smp1/非特权离线：

- run.d1FzXeBv：211宿主、默认双Clippy、RV ext4-file-probe Clippy，真实带洞文件与原路径/目录/EOF/错误探针、默认contest双ELF恢复通过，任务/取回/整体均0。
- 文件13568字节，debugfs明确extents(0)、(2-3)，logical1确实未分配；内核4块输出、宿主原文与debugfs dump三方逐字节一致，SHA `cd394e885dc8d79fdc4307d7e7e0dc843517da64c8a5ff575a88d21b39aef7b1`。Codex独立解析串口hex再次比较，零块之外的数据及尾部保持。盘SHA `608e2c6d1c3d284dde902b5a18ee2d8ba59f779d965e6b0fab1154a66392a8c6` 不变，共1624扇区请求；不由此推导性能增益。完整日志在logs/remote/run.d1FzXeBv/logs/。
- 新增6项宿主检查：内部/首尾洞、跨洞非对齐读、EOF余量、1GiB全洞文件的有界64KiB与尾读、重叠/逆序/逻辑回卷/物理零与越界、unwritten/depth错误不写输出、目录洞在布局和枚举仍拒绝；旧外卷无I/O和中途I/O前缀契约仍过。
- run.mn9sHEkL：相同归档默认启动基线中33候选（32官方项+辅助test_echo）均实际进入U，refused0。clone不再not_run，而是原checker失败，真实未知调用220/260；没有把文件修复冒称已实现clone。32项为6支持通过、24失败、1用户fault、1原checker通过但机制未实现，原checker全通过数仍7。逐项帧/heap/live恢复、正常关机；任务1代表未通过项存在，取回0。

初版run.xBALYNzr/run.KnebmEAX（d2f4da25…）也有读取/克隆进入证据，但在32位边界收紧之前，不代替以上最终快照。没有本阶段全smoke、平台、LTP或LA文件执行；LA仅构建。源码/磁盘/原始失败均保留，未暂存提交。

### 选择与贡献

该变化补普通文件必要语义，复用原只读BlockRead/卷身份/数据读取路径；继续保持未实现格式明确报错，避免为单个ELF做读取特例或引入新的缓存/写依赖。代价是仍限4KiB、内联4extent等范围，不宣称全ext4。Codex直接实现、源码与字节证据审查、服务器验证并撰写记录；先前格式层涉及MiniMax，不归开发者独立掌握。

```text
feat(fs): read sparse regular files without masking format errors

Represent validated logical holes separately from initialized data blocks.
Bound range maps to a 64KiB read, clip zero filling at EOF and retain strict
directory coverage, extent ordering/range checks and IO error propagation.
Reject 32-bit logical-end wrap rather than widening it into a valid hole.

Validation: 211 host tests, dual-target Clippy/default builds; actual sparse
ext4 byte comparison against host/debugfs and unchanged image; default basic
baseline now executes all 32 cases plus auxiliary ELF. Clone still fails its
unimplemented process calls; six supported passes, not a scoring claim.
No full smoke/LTP/platform/LA user execution. Codex implemented/tested/wrote
docs; earlier work involved MiniMax and format sources remain attributed.
```

## 为什么先做独立读取子集

RV已有固定v1只读扇区路径，官方六项仍由initrd投送。下一目标是从真实ext4盘读取程序，继而接入文件对象和系统调用；没有因此获得磁盘写入或平台提交授权。超级块/根inode/多块目录、同卷绝对路径和普通文件read_at已审，结果与修正见本文收口；磁盘ELF正在接入，不提前声称完整文件系统可用。

Codex直接审查本地rsext40.1.0-pre.0的mount代码、Cargo声明与run.7vsygJb6日志：该宿主实验dirty归档 `98e86678ca6b563835842a126d7413f5c73ab0581d9d5e5f7887960c1d6edac3`，固定镜像离线，Status0表示实验流程完成，不表示三种模式全部成功。clean 64MiB/4KiB ext4默认features（journal、64bit、extent、metadata_csum等保留），inode256、desc64。镜像SHA `6c7b810385ef14f2ff41a4607df6ef7e0720c5ff0ed174497a035df9bbbf92be`，实验前后不变。

count模式读8块后尝试写inode table block41，后端拒绝，库mount末尾flush.expect导致panic；is_readonly=true的guard模式也在同处panic。overlay模式将这一次写留内存，mount成功，12KiB跨三块/两层目录/空文件/EOF与宿主字节相同；它证明候选在该镜像上可读，不是内核可用或真正无写请求。实验的整体Status0不能掩盖两份exit101。

不采纳“overlay+catch_unwind作为硬前置”的方案。当前内核两个profile均panic=abort，no_std内核没有据此获得可用unwinder，宿主异常捕获不能直接迁移。overlay增加一套状态来吸收并非读取所需的写，仍不解决panic错误传播、恢复位和完整性检查；只读阶段不应先引入这些额外机制。rsext4缓存常量的总量估算也不能独自证明必须扩堆，应据实际峰值决定。

因此选择小的无写接口格式层：显式字节解析、受限extent/目录、checked范围、错误返回，复用已审BlockDevice，不重写VirtIO。代价是支持范围有限，不能冒充完整ext4；写入、日志、复杂目录/extent与多挂载仍需另选方案。未来可在相同BlockRead/文件对象边界后换用修订后的有界库或继续实现，不依赖把整个参考OS导入。

## 入口与首个范围

纯no_std格式模块与实际块设备分开。4KiB读取适配用8次现有512B read_sector顺序聚合，任一失败即停止解析该块；不为读取ext4扩大DMA请求/预算或绕过其所有权。首版whole-device、4KiB、clean，明确拒绝needs_recovery/ERROR与未知布局incompat，验证超级块/组描述符/根inode范围。

root inode2必须directory。首版只解析inode内depth0 extent，最多4项且有总大小上界；洞/unwritten/indexed或更深extent按尚不支持拒绝。目录rec_len/name_len/对齐/块边界/inode号均检查，不把磁盘字节转Rust结构引用，不把坏输入送panic。名字是字节，不假定UTF-8；回调借用不得越过持有块缓冲的生命周期。

metadata_csum等只读兼容位的接收与实际校验分开记录；没有CRC比较就不能称checksum通过。当前不是磁盘修复器，不回放journal，不做自动创建root/lost+found。首个门只接受已校验结构的根目录枚举，完整路径、普通文件读取、ELF/FD均后续实现。

## 来源与候选边界

rsext4仅为被评估候选，不进入正式vendor或内核依赖。执行者核对其VCS声明4723849db438d33204d47a18e15436465f2eb8f8、package摘要32c9e89b7c4314992d8b2f6147e8637cc7a578a8d0df083e516bde4b23a0b25d和40登记文件一致；多出的cargo-checksum.json是本地副本，不在原登记清单。Cargo声明GPL-3.0-or-later OR Apache-2.0 OR MIT，两个本地包均无LICENSE/COPYING文本，不能借其他项目的顶层许可充数。以上声明/文本缺口均保留，不在此给出再分发法律结论。

新解析器只参照格式定义/接口，不复制候选FS算法；准确常量来源须由实现任务记录到代码与references。不把第三方规范、结构定义或实验材料归本项目原创。

## 验证计划

固定比赛镜像生成独立clean ext4盘（journal/metadata特性不偷偷关闭），debugfs提供目录基准；RV只读后端输出实际根目录与超级块摘要，宿主逐项比较，镜像前后摘要不变。纯格式反例覆盖坏magic/dirty/恢复位/未知布局/范围溢出/坏extent/目录零长度或跨块。实际内存、支持范围和源码快照随结果记录；目前没有新执行结果，LA只保持构建，不能移记RV结果。

## 初版实际根目录结果，格式机制尚未通过复审

4dcb787e…正常结束，run.bKZUwoBj的归档 `26bcce46f8a77e2c6bae034a24ba995278ea854b74eedd41b4027c51a15a5975`、dirty、Status0。Codex直接读task.log与ext4-probe-run.log：126宿主、RV feature Clippy与默认双构建通过，实际root inode2/mode0x41ed、5个目录项（含点项）与宿主枚举对上，32个512B请求。盘为64MiB/4KiB、inode256/desc64，features为compat0x3c/incompat0x2c2/ro0x46b，metadata_csum=1而integrity_verified=0。该次实际盘SHA `23158bfb1191b99ac99042060262cf8fdd2b69c5129573aab025be84ad53833b`，运行前后不变；报告中多次建盘摘要不混用。

这一观察成立，但不验收格式层。Codex直接源审发现：

- 初版allowlist容忍journal-device、dirdata、casefold等未实现/未证语义；dirdata更被错误解释为全零尾。既有本地lwext4的ext4_types.h定义说明data in dirent，不是空尾。仅因位号存在不能声明支持。
- 全零尾提前成功绕过rec_len0检查，会把损坏块静默截短。标准checksum尾要按其inode0/长度12/类型0xde/块末位置识别，CRC未算仍如实声明。
- 目录inode号未对照总inode数，公开可构造的SB/GD几何能绕验证；safe函数可能除零或切片越界。read_inode还可配错group。边界必须在FS范围和设备范围同时成立，不能靠设备更大掩盖损坏表地址。
- eh_max、64bit/desc一致性、最大extent初始化长度0x8000语义与htree/extent索引说明需要修正；不把有界性建立在错误字段含义上。
- 格式层分配应可失败；建盘脚本不能rm或格式化一个环境变量指定的已有盘；checker不能用UTF8替换把不同字节名视为相同。

任务47414029…先收紧以上接口与具体反例，不推进路径/文件/ELF。初版“坏盘永不panic/全部checked”的说明超过实际代码保证，必须以修复后的实现和试验约束为准。

修订47414029…在run.aLocScQ8（dirty归档 `dbafde75ca001c2a621923aceaeacc114e84108359b33372983bf05bdf3a423f`）通过147宿主/双Clippy、RV根枚举及默认双构建；Codex直接检查私有几何/Reader/本组inode计算/FS容量范围/固定extent与try_reserve，认可对应修正存在。盘SHA `8e1552fa426ae4276f11dc803b85694a70a854ed7e793116fb6c1bf1b7e0fbc6`，clean默认特性不变，40sector请求（多一次内部GDT读取），单块5项目录仍对上。

但该轮把checksum尾错误限定为整个目录最后一块、把inode0空闲记录限定块尾全空字段，仍会拒绝合法多块/删除后的目录。INDEX_FL也被误说成非extent的block-map，而实际是可与extent共存的HTree目录索引；FILETYPE未知0也合法。Codex据源审要求7f37f792…只修这些并实跑多块目录，再继续路径/文件。前一任务“块末尾”指每块边界，不是整个目录最后块；修正此歧义，不保留错误语义。源码引用中的vendor/rsext4路径也需指向实际外部副本，避免误以为已引入正式依赖。

## 目录格式阶段收口（已审）

7f37f792…在bb14de98…先实证3块505条目录；Codex复审又发现普通记录rec_len可吞掉预先验证的checksum尾，49149bb0…将普通记录链上界固定为4096-12（有checksum）或4096（无checksum），结束offset必须精确命中上界。尾单独按形状验证，不混入unused数据记录；新增吞尾/提前结束反例。Codex直接读最终函数/测试和run.qwm74zKo的元数据/日志后，接受本阶段的有限目录格式接口。

最终run.qwm74zKo，dirty归档 `b01fa916b652712bf1f5b2f2a616f226ba1dd425c05fe97b15d73faecf85fe4d`，基于7b6965e、固定镜像/工具链/资源，Status0：158宿主、双架构Clippy、RV ext4-probe Clippy及真实根枚举、末尾默认双构建。盘SHA `456fa308ff751e9a09587d2db7dda5a0d16127ede8d46c95e637019109f23797`，前后不变；root size12288/flags0x80000、extent count3/depth0/blocks3，505条与debugfs原名hex顺序一致，56请求。没有重新执行旧smoke/六例/四块mode，不把旧ab661d44…回归移记到此快照。

当前不变量：已验证几何只能经解析器构造，inode按号自行查本组GDT；表/extent同时限制在FS与设备范围；只有4个明确incompat位被接受；目录<=16块、inode内depth0<=4extent、按逻辑连续范围读取。每块checksum尾只验证结构、不算CRC；未知类型0允许，普通unused记录仅用有效长度跳过。HTree与extent索引分别拒绝，非本阶段特性不凭位号存在宣称支持。Little-endian Reader与固定extent数组/可失败名字和条目分配避免裸结构解引用与不可失败扩容。

下一任务4170c5cd…仅推进同卷绝对路径和普通文件read_at，尚未交付。设备长期拥有与只读BlockRead边界保持，不新增写/FD/ELF或LA路径。源归属/失败过程透明，文档由Codex定稿，未经具体授权没有暂存/提交。

提交草案：

```text
feat(fs): parse bounded read-only ext4 directories

Validate clean 4 KiB whole-device geometry, bounded inode extents and
linear directory records through a read-only block interface. Keep parsed
geometry private, derive inode groups internally and bound all disk ranges.
Handle per-block checksum tails and unused records without treating a
truncated or overlapping record chain as success. Use fallible allocations.

Validation: run.qwm74zKo, dirty source b01fa916…; 158 host tests,
dual-arch Clippy, RV feature Clippy, real three-block 505-entry enumeration
against debugfs, unchanged image digest and restored dual-arch builds.
No smoke/official-case rerun for this format-only revision; no CRC checking,
HTree, indexed extents, path/file/ELF loading, writes or LA storage execution.
MiniMax implemented/tested; Codex reviewed source and actual logs, corrected
format assumptions and authored docs. Format definitions remain attributed.
```

## 路径与文件阶段初版：已有真实字节，接口仍需修正

4170c5cd…交付run.l1FaGL4Z，dirty归档 `9cf9aba96cef152e8bc18bf7051375aa1dfbb13920c929dd82ff126b9316fd04`、Status0。Codex直接读ext4_file.rs/探针/脚本与日志，并独立把内核四chunk合并为13568字节，分别与宿主data.bin及debugfs dump原文件逐字节比较，全部相同。盘SHA `d62bfe71dc2e8672070460998faf98fe801c4e307dac73ed4a46849c30f1445f`，前后不变；188宿主/双Clippy、RV feature和末尾默认双构建通过，960扇区请求。原跨块定位错误、probe长度错误、feature门禁和checker正则失败保留。

卷拥有D与已验证Superblock，单次read_at<=64KiB，按真实inode size裁剪，EOF/空文件不改缓冲后缀；底层中途Err可留下已读前缀，调用者必须丢弃，不声称原子事务。仅绝对字节路径，上限4096/255/32组件，symlink/特殊文件/HTree/深extent/洞/未初始化extent保持不支持。尚无ELF/FD/写/LA路径或新官方项。

Codex复审发现两个实际API缺口，ca78169c…先修后验收：lookup对'.'先continue，/regular/.会绕过目录类型检查；Node只存ino/模式/大小而无卷身份，外卷Node会被当前卷按同ino解释成另一文件，重读inode不能证明关联正确。root/parent类型及跨卷无I/O反例也须补，真实fixture再加入两层子目录而非仅root/subdir。当前只接受上述字节观察，不认可全部路径/节点接口安全。

## 路径/普通文件阶段收口（已审）

ca78169c…在run.Z0ze51Lf，dirty归档 `0e2739ad6e51f3bf9f7996760b7223b15b7c1bf635aca02923954d5818c34ac4`、固定环境Status0。Codex直接读owner检查/checked身份计数/root-parent-dot逻辑与实际日志，确认194宿主/双Clippy、RV feature真实嵌套路径/13568字节完整及跨块/尾/EOF/空文件/错误，默认双构建。盘SHA `52e529b979abec1adbd1489d44fae96ac2d583e4bf9dbf1256d106186e2bc0c5` 前后不变；1640扇区请求。卷外节点拒绝和第二数据块I/O失败是宿主provider定向实验，不冒充RV硬件故障或跨真实块设备试验。

同卷关系由私有owner身份与ino组成的Node保证；身份来自checked单调AtomicUsize计数器，耗尽返回Exhausted、不复用、卷移动不改变身份。它只分配数值，不保存全局FS状态；Relaxed只用于唯一性，不承担其他对象发布同步。read_at/extent_layout在I/O前拒绝外卷Node，缓冲不改；实际读取仍重读本卷inode。root和parent返回目录前检验类型，每个路径组件先检验当前为目录，因而/file/.也报NotDirectory，而非词法抹除绕过。

ReadOnlyVolume<D>拥有设备/Superblock，&mut调用串行完成读取，文件大小不导致整文件自动分配；每次借用out<=64KiB。坏路径/类型/偏移边界返回明确错误；底层中途错误保留前缀改动的契约已测试，调用方须丢弃Err结果，ELF适配器不能把它当完整程序。没有完整的cache/VFS/FD/写系统，目录和extent范围维持前述限制，CRC仍未计算。

真实嵌套为/subdir/nested及其中inner.bin；../data.bin与./data.bin均回到相同inode，/data.bin/.在真实RV路径返回NotDirectory。当前有能力读取的这些文件是自有fixture，不是官方新增测例，RV6/32 LA0/32不变。没有重复旧smoke/六例/块四mode；旧块基线ab661d44…证据不移记本快照。

下一任务1fd794f2…把同一ELF loader抽为安全字节入口，由initrd和磁盘/init适配器共享；当前尚未发生磁盘程序执行，不生成虚构状态。

提交草案（未暂存/提交）：

```text
feat(fs): resolve bounded paths and read regular ext4 files

Own validated geometry with each read-only volume and bind nodes to a
non-reused volume identity. Resolve byte paths component by component,
including directory checks before dot/parent handling. Read bounded file
ranges across extents, preserve EOF and report partial output on IO errors.

Validation: run.Z0ze51Lf, dirty source 0e2739ad…; 194 host tests,
dual-arch Clippy, RV file probe with nested paths and 13568-byte comparison
against host/debugfs, unchanged image and restored dual-arch builds.
Provider tests cover foreign nodes without IO and a mid-read failure.
No old smoke/official-case rerun in this step; no CRC, HTree, deep extents,
sparse files, writes, FD or disk ELF acceptance. MiniMax implemented/tested;
Codex reviewed code/raw bytes/logs and authored docs. AI scope is recorded.
```
