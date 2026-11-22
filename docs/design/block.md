# 块设备接入：发现阶段与待审设计

## 当前问题与选择

现有六项RV官方程序仍由initrd投送。文件/路径/execve等基础能力需要真实块设备与文件系统；继续只扩展标量syscall不能替代这条路径。盘点时run.sh没有磁盘入口；目前已加入仅RV可选只读后端，固定v1设备的扇区读取/有界失败阶段已验收，最终证据见本文收口部分。尚无ext4或LA用户态/PCI驱动结果。

按依赖分为三道验收：RV受限DTB发现与内核映射后的只读设备标识；有所有权与有界失败处理的真实扇区读取；再选择ext4适配并接入文件对象/FD/ELF。LA保留默认构建与回归，后续根据实际PCI传输接入，不把RV MMIO代码换基址就称双架构驱动。

发现阶段不引入外部库，只读magic/version/device/vendor寄存器。随后选择本地已有MIT virtio-drivers 0.7.5，原因是其同时包含MMIO v1/v2及PCI传输，可复用协议实现而把本项目工作集中在内存、安全接口和生命周期。自写小驱动会减少依赖，却要重新证明队列布局、屏障与失败回收；不为维持零依赖而默认重写全部协议。实际11包离线闭包、源码校验和许可证已锁定，见references.md；没有搬入axdriver/ArceOS运行时或整个参考内核。库的v2/PCI代码可编译不等于本项目已有对应实跑。ext4库选择另审，当前不引入lwext4_rust或承诺其许可证方案。

## 必须守住的边界

DTB是有界输入，compatible不构成任意物理指针解引用权限。第一版只支持已核对QEMU virt的8个4KiB槽平台窗口，校验reg、cells、status、父总线地址关系、范围/重叠和数量；不支持的地址翻译明确拒绝，不暗中按恒等关系解释。寄存器采用32位对齐volatile访问，设备映射RW/NX/U=0；MMIO不是IdentityRam。

RV的0x10001000等MMIO数值落在当前用户窗口[0x1000,0x40000000)中。映射必须在用户空间继承时仍为U=0，且用户映射不能覆盖保留区；不能只写“不在用户窗口”。后续高地址迁移是可选布局演进，不用迁移计划替代当前隔离证明。

DMA尚未实现。IdentityRam当前构造条件明确排除设备并发写，不能拿这个标记为DMA竞态背书。队列/数据必须有稳定物理后备和专门CPU/设备所有权转换；发布描述符、通知和读取used ring需按协议屏障，不以volatile代替顺序。连续物理帧是当前可控实现选择；不能泛称所有Vec都天然不连续或禁止任何受验证堆缓冲。

候选库Hal要求零化连续dma_alloc、匹配dma_dealloc、share/unshare配对。同步read_blocks内部无限轮询，不能在外层声称加了超时。非阻塞read_blocks_nb的req/buf/resp在返回后仍由设备借用，必须长期拥有且不访问，直到complete确认；不能超时后返回并释放栈。超时后设备进入有限故障状态，reset确认前保留其队列/共享帧而拒绝新请求，或采用已证实的停机释放协议。正常完成与已确认停机应回收；无法证明设备停止时的有限隔离保留必须如实记录，不能同时声称无泄漏且立即释放。

## 盘点审查中的纠正

MiniMax报告的服务器探查位置为probe.9engoTn9；原报告不是独立证据，正在要求取回DTB与日志。Codex已直接读当前run.sh、分页MMIO表/用户页访问、IdentityRam和本地候选库Hal/mmio/queue/blk源码，确认以下问题：

- DTB无version属性不能推断legacy；版本由MMIO寄存器0x4读取。候选库也明确区分1和2。
- ext4主superblock位于文件系统起点后1024字节，即512字节扇区2；扇区0可以作为普通读对照，不能叫超级块。
- 旧ref/doc/oscomp.md的smp2、128MiB和制作命令是材料中的例子，不能当作本届参数/固定盘事实。现阶段仍按获准smp1、固定镜像运行，不改成双核或格式化既有盘。
- 已有build.sh用非隐藏config/cargo.toml和--config，不必为vendor强制新增.cargo复制步骤。引入时应使用完整锁定的本地依赖闭包并验证离线，不改全局环境。
- 探查无version、dma-coherent的位置与传播、LA设备缺失等报告推论必须对照实际树/寄存器，不能直接当通用硬件结论。

官方OASIS VirtIO与kernel.org ext4页面本轮访问失败，未据网络页面声称核实；候选接口结论以上述本地源码为直接依据。后续按实际版本核对规范与设备行为。

## 验收与证据

任务fbd21416…只实现发现与读标识：无盘/只读自有盘，真实分页后读取默认版本，可另测明确force-legacy模式；候选与U=0映射、拒绝边界、完整命令/DTB/源码摘要一起审查。尚待报告，不提前记通过。

块读阶段拟采用只读后端的自有fixture，记录全盘摘要、读取多个非零模式扇区并和宿主原字节比较，覆盖越界/无设备/未就绪。后续ext4应另比较超级块与真实文件内容，不把读出几个常量当完成文件系统。不操作或覆盖用户既有比赛盘；失败、超时及LA未执行保持分列。

## 首轮发现结果与拒绝验收项

Codex已直接读取取回的probe-9engoTn9属性文本和本轮源码/元数据/实际QEMU输出。run.al0w3PTw（fmtcheck）、run.tPetuMb7（发现探针）与run.1yDJgIdf（完整smoke）均Status0、dirty归档 `67794bd48882de5f9165495b90b441626dcaaca067e9d7534c5f43eaf622838d`。96项宿主/双架构Clippy、46通过/2 LA NX XFAIL与用户/nested保持；默认双ELF恢复。

带自有1MiB raw盘（readonly=on、bus.0、smp1）实跑slot0寄存器为magic=0x74726976、version=1、deviceid=2、vendor=0x554d4551，其余七槽id0；无盘八槽id0。fixture摘要 `787885a7f2af9a3bd61313cc7b2d40845b8a0da5da060e52e581e16b9bee14ad`，没有读取扇区。复制后的用户页表八窗口均device/U=0、覆盖返回AlreadyMapped，这是日志中的直接观察，不从DTB猜版本。modern尝试使用无效class选项，QEMU有明确warning且仍返回v1；不能算v2验证。

但首轮代码/验收存在需要修复的缺口，任务1830cc12…正在处理，不能用这些通过日志绕过：

- FDT把缺失ranges与显式空ranges都当“不翻译”，且只看直接父节点，祖先翻译会丢失。与当前固定平台约束相配的修法是只接收根/soc的直接子设备且/soc明确空ranges，拒绝其他路径与歧义，不扩通用翻译。
- check_user_isolation打印错误后继续；脚本只看退出和PANIC，零候选/错权限/遗漏检查仍可能打印PROBE OK。需明确失败结果及严格输出检查，配缺行/错权限/计数的否定样例。
- DTB导出命令与实跑不同，且吞错；带盘/无盘调用缺timeout。需同配置证据和有界等待。
- SlotIdentity仅按id计block，即使坏magic；空槽寄存器注释互相矛盾。需将原始观察与已认可设备类型区分。
- map_device接口过宽，需限制已校验单槽及失败flush；DISK对LA应明确尚不支持而非套RV总线。

首轮还出现过早期Vec分配panic、1+1 cells错误假设、测试编码错误和feature lint问题，均由MiniMax修正，原失败日志应保留。该过程支持“先发现、审查后再DMA”的分阶段选择；当前仍无队列/DMA/磁盘/ext4，官方进度不变。

发现修订轮1830cc12…补了缺失/非空ranges区分、固定/soc路径、重复槽拒绝和Result失败传播，已观察run.6mrd8T7W的严格checker带盘/无盘通过与默认构建run.Ez9Cs21l同dirty归档5e0374a15c186279be5af22351537e2c0f624489e95c4dd9a337219eda8547c1。102项宿主check为run.2M6ORNOe归档53bb7535d9feb62e48ed75642df1165847bbda41efb301757018f751d885220e；执行者声称解包内容相同且只是mtime差异，Codex未独立比较这两个远端归档，不写同SHA。未重跑全smoke，沿用上一快照46/2仅作历史回归，不移记到新版本。

复审仍发现：cells_declared实际上任一属性就为true；checker的字典丢重复slot且不验证实际地址，window检查未强制八个不同准确地址；隔离探针只比部分权限，不能声称完整Mapping不变。a4d56148…限于这些小修和最小复验，再收口；不因上轮打印PASS跳过。modern仍未测，执行者尝试过无效选项不证明镜像无法支持v2。

## 发现阶段收口（已审）

a4d56148…交付后Codex直接检查FDT、完整Mapping查询/比较、统一flush和严格checker，确认前述具体缺口收紧。run.Z7doFVeF（virtio-probe.sh）与run.u8E0rXnF（make all）同dirty归档 `6410faa00ee60c5a1fce846c737678f98be920c5b525a7c409acf099b74f61b0`，Status0；run.o51iNvSH格式/check为另一归档 `65ac678cd99f0a88dec81a66fda4b1a82ad0f7a17d37cb81dc2c74731ce39377`，104项宿主和双架构Clippy通过，不称三份归档同SHA。实际命令、两份DTB和完整输出均在对应logs/remote目录。

FDT明确双cells且显式空ranges；缺任一声明、其他总线、嵌套和歧义跳过，重复槽拒绝。探针对每槽核对物理地址=槽地址、4KiB、完整DEVICE权限，覆盖失败后Mapping整体相同，临时用户页表Drop后帧恢复261058。只交出Mapping副本，不暴露页表可变引用。全量旧smoke未重跑；当前修订仅改变发现约束、探针/脚本/只读查询和专用单槽接口，不把旧46/2记成新版本执行。

strict checker在两份真实日志通过，14个离线样例（两好样例、12个缺失/重复/地址/权限/计数/死亡/标签等错误）按预期接受/拒绝；正常拒绝要求exit1且无traceback，避免脚本崩溃冒充正确检测。所有运行与布局DTB导出有30秒上限，-nic none与实跑设备一致；布局树没有kernel/initrd，明确不声称与实际启动DTB逐字节相同。modern仅有checker模式，没有实际v2运行。

阶段选择维持：可依赖的固定RV发现/内核映射与只读标识已审；没有DMA或读扇区。下一阶段锁定MIT virtio-drivers的最小离线闭包并提出HAL/超时生命周期接口，再审后执行真实请求。库复用是按当前协议复杂性与双传输后续路线选择，不宣称全局最优；无第三方框架骨架、GPL文件系统依赖或LA PCI结果。

提交草案（待具体授权，未暂存/提交）：

```text
feat(riscv64): discover bounded VirtIO MMIO slots

Parse the fixed QEMU /soc identity bus with bounded, unambiguous candidates.
Map approved slots as kernel-only RW/NX devices and read transport identity.
Preserve user isolation, reject replacement, and compare complete mappings.
Add bounded read-only fixture probes and strict report failure checks.

Validation: 104 host tests and dual-arch Clippy in run.o51iNvSH;
run.Z7doFVeF/run.u8E0rXnF share dirty source 6410faa0… and pass
with/without-disk probes, 14 checker examples and default dual-arch builds.
No full smoke rerun on this revision; prior snapshot retains 46 passes and
2 LA NX XFAILs. No DMA, sector read, ext4, LA PCI or v2 transport acceptance.
MiniMax implemented/tested; Codex reviewed code/evidence and authored docs.
```

## VirtIO离线依赖阶段（已审，尚无设备操作）

任务10884e85…仅引入可选virtio-drivers0.7.5与11项锁定闭包、编译绑定。Codex直接读Cargo.lock、config/Makefile/remote脚本/绑定模块和run.rPrgr9sh日志，并独立计算vendor中695个登记文件的SHA256：无不符，11个package字段均出现在lock中。这是与本地清单一致；未另取发布包核验真实性，不能扩写为独立确认“与远程发布逐字节相同”。原目录只作复制来源，未修改第三方源码。

run.rPrgr9sh归档 `8afaad852e829a0e04135d938dd8616dbada94530900eec97f583f936cd260b3`、dirty、Status0，feature宿主104项/双目标Clippy和实际feature双构建通过，日志有Compiling virtio-drivers；恢复默认双构建。ELF字符串计数作为辅助引入证据，不称运行过库驱动或证明全部方法可用。默认check在另一次run.1fc585f7，不称同SHA。未重跑smoke/官方六例，也无DMA/MMIO写/扇区请求。

依赖使用非隐藏config/cargo.toml作source replacement，所有构建离线且锁定；kernel的static relocation/帧指针标志改按两个裸机target配置，避免污染宿主proc-macro链接。原失败包括错误vendor相对路径、缺byteorder、宿主静态重定位链接失败，均保留。未来移除隐藏文件的真实平台构建尚未验收，不由当前服务器快照推断平台打包行为。

## DMA实现决策（进行中，未经代码验收）

下一任务f55daa02…选固定页对齐.bss arena（建议64页256KiB）与独立有界元数据；它随kernel_end被启动保留，避免把带借用的FramePool塞进伪static状态。代价是固定占用与容量上限；当普通分配/动态设备需要出现时再审可回收池或生命周期guard，不预先引入全局通用DMA管理器。

arena以UnsafeCell提供原始字节地址，必要Sync须明确单hart关中断/元数据短锁与CPU设备所有权，不能说“静态arena自动无别名问题”。share/unshare采用bounce来限制设备地址域并简化当前隔离；这不是由临时引用数组推导的必然结论。read_blocks_nb的req本体是调用者借用，稳定拥有对象可在设备访问期保持有效；队列临时数组不是悬垂请求头。用户缓冲仍须先经统一拷贝，不能直接传用户VA。

至少保留设备/队列/请求直到complete；超时则有界stuck并拒绝新请求，未确认停机前不Drop/unshare/复用设备仍引用区域。库Drop只看queue_unset，不能单靠注释证明pending DMA停止。首版可保留到关机，但必须披露占用，不能称完全回收。公共请求上界512字节/一在途，先预算以处理Hal::share无错误返回通道，禁止把0地址送设备或可触发耗尽转panic。

使用自有Transport包装在通知/配置边界加入IO屏障，库内ring内存原子顺序保留；cache一致性与指令顺序分开，不把PCI节点dma-coherent移给MMIO或声称RV树无PCI。只有当前QEMU内存环境是目标，实板cache支持未验证。尚待实际源码/真实读盘后复审，不提前验收本方案。

## 首读已有实证，DMA机制尚未验收

f55daa02…触及900.4秒上限，监督器确认停止，未有完整成功报告。Codex没有重放原任务，而是直接检查遗留dma.rs/arch/riscv64/block.rs/block_probe及脚本、取回日志。run.jJ5siWoq（block-probe）与run.WBfwoZyo（fmtcheck）同dirty归档 `5f27d972f68d64306a75036121af0b188c8ef5658febec1d5c0d51bb2d30bf32`，Status0；前者带盘/无盘与默认双构建成功，后者104宿主/双Clippy通过。

自有raw fixture为32768字节/64扇区，SHA256 `de7c9b9f774720df5625eb657568a99abceff07d8e3daf691a1032aeaf1ce0f1`，readonly后端。Codex独立读取回原文件和内核输出，将sector 0/2/7/0的四组512字节逐字节比较，全部相同。容量64、边界sector64在提交前拒绝，计数仍4；arena读前/读后为2/64页、1live、0fault。无盘报NoDevice。这个原始读盘证据成立，但不代表下述失败安全已验证，也不增加官方basic项数。

源审发现并拒绝以下安全实现，任务90fcfe04…只修这些，不进入ext4：

- Stuck字段保留Box仍不够：BlockDevice普通Drop会销毁设备/队列/请求，超时后设备还可能访问。需真实的完整生命周期保留与不可重复open，不把Rust局部状态误当永久资源所有权。
- Hal::share不足返回0错误地套用了dma_alloc的约定；库会把share0写入描述符并发布avail。notify不发也不能阻止设备自行轮询，不能声称安全。固定单请求预算需覆盖间接描述符第四份共享以及页/记录槽；共享意外失败须在返回地址前fail-stop，而公开可达预算不足正常返回NoMemory、不提交。
- 完成错误不能一律判“已收回所有缓冲”；需要区分设备响应错误与尚未回收的队列错误。配对失败也不能返回成功数据。
- deadline不能在时钟失败时猜10MHz，提交前必须获得有效截止；无时基/溢出明确报错。
- 未实现PCI的mmio_phys_to_virt不能返回dangling指针，arena静态section和kernel_end覆盖需核实；安全注释中可移动/任意写等说法需纠正。

此前还保留VirtioMmioSlots.iter编译失败、无盘checker误期望两份arena记录失败；后者已修正。进程超时记录不改写为成功。当前认可“在此快照读到真实字节”，不接受通用DMA/超时安全；受控超时/预算耗尽尚未运行。

## DMA修订后的当前机制（失败门仍待补验）

90fcfe04…正常结束。Codex直接复审现有Drop/claim、HAL share与预预算、截止和完成错误分支，核对最终运行实际为run.o34Nc6zB（报告中的run.$(ls -t)是转录错误），dirty归档 `8722ec47f835ab971d5e80eb878014ad800bf1c3194b26922a0ff9770b81113d`、Status0。真实四读/越界/无盘与默认双构建通过；104项check是独立run.aqIR870I、归档 `9ddfb47e9c5c007eaaee6a0b3fa9f693ddc714fe7476ab4cfe4317f8015c9532`，不称同快照。

设备改为Option<Box>拥有，Drop显式取出并forget库driver，Stuck请求也取出forget；exclusive claim一次取得后本次启动不释放。此方案通过保留避免尚无reset确认协议时过早回收。正常完成的请求bounce归还，队列2页及driver Box仍保留到关机；这是固定容量、单设备实验的明确代价，不等价热插拔、重开或全资源回收。后续文件系统应让设备对象实际被长期拥有，未来确认停机后再设计析构。

请求预算4页/4记录，覆盖三buffer与indirect descriptor list；缺预算在提交前NoMemory。dma_alloc可按库约定返回0表示失败，share不能返回0，意外违反内部预算在发布地址前fail-stop。缓冲描述符与ring内存顺序由库处理，Transport通知前fence iorw,iorw；当前只面向QEMU，不以此声称实板cache维护。DMA arena存储分离为全零.bss、元数据为.data，运行核对0x80221000起的256KiB位于bss与kernel_start..kernel_end保留区。启动FramePool不会分配这部分，不能用“所有RAM恒等映射”替代所有权依据。

截止在提交前检查真实Clock，不猜频率；IO/Unsupported为设备已回答且库完成回收后的错误，未知队列完成错误和HAL配对失败保留上下文并Stuck。只有成功complete后复制回调用者，用户内存接口仍未接入。

注意同步论证须区分：bounce输入/输出在设备访问期CPU不触碰；ring本来由CPU/设备共享，其索引/描述符遵守库的原子、volatile和发布/消费协议，不能把“不同时访问整页”泛化到队列。下一任务a5fa6461…用真实服务器执行预算拒绝和受控未确认完成/Drop：后者故意忽略完成，证明保留路径，不证明物理设备真的挂死。当前这些错误路径尚未运行，机制整体仍待收口。

## 统一收口证据与验收

b7588926…正常完成，Codex直接读最终run.iqYG0yze与run.ADz5YLxp的run.txt/task.log、相关源码/注释与block日志，接受固定RV v1只读块设备阶段。两份归档同为 `ab661d44fe1891765746a631e6578f5fd14cd190735fabe96cb2a006ca68773a`，基线7b6965e且dirty；固定镜像nightly/8CPU16GiB/smp1不变，Status0。此后Codex只定稿文档，不把后续文档编辑冒充已经被该归档测试。

复现命令：

```sh
make check
bash scripts/block-probe.sh
VARIANTS=adapted bash scripts/official-basic.sh write getpid uname brk gettimeofday sleep
bash scripts/official-run.sh write getpid uname brk gettimeofday sleep
make smoke
make all
```

104项宿主/双架构Clippy；block-probe脚本运行普通带盘/无盘、页/记录预算和受控未确认完成，共四mode。预算实际59页占位和12条记录占位，均NoMemory/提交0/缓冲未变，归还后恢复2页1记录并正常读。超时实际提交1、第二读Stuck且仍1；保留536字节context（数据512）及稳定地址，arena在整个driver Drop前后均6页5记录，heap均3allocation、2095904free，重开AlreadyClaimed。它是驱动故意忽略完成的注入，不证明物理设备/模拟设备真的没有完成；QEMU是模拟环境，不称实板验证。首轮错误比较了请求分配前heap基线而失败，最终改用Drop前正确基线，失败过程保留。

普通模式四次sector0/2/7/0均与fixture逐字节一致，fixture32768字节、SHA `de7c9b9f774720df5625eb657568a99abceff07d8e3daf691a1032aeaf1ce0f1`。正常请求bounce归还，2页queue与driver Box按策略保留到关机；无盘0页0记录。不把这些资源保留称零泄漏或已安全reset。arena固定256KiB上限、单设备/单请求、仅512B读取、v1/MMIO和QEMU环境是当前边界。

六项官方仍在独立initrd实例执行，非本轮磁盘加载：write2/2、getpid3/3、uname2/2、brk3/3、gettimeofday3/3、sleep2/2，均exit0、live0、帧261040→261040。全smoke46通过/2 LA NX XFAIL保留；user两profile各三轮十二场景及两定向项、nested单项另列，默认双ELF恢复。未新增官方用例，RV6/32、LA0/32；FS/调度/LA PCI/用户态仍需推进。

统一回归先失败两次：run.Pb5U86v5误从源码归档排除整个外部测试快照，run.BrpTsjO8的宿主ELF验证器缺本地vendor config；两者均修脚本后重新冻结。当前只排除official-basic/out生成物，保留外部源投送而不入Git。没有修改官方程序或原checker，不删旧失败。原始日志/盘/ELF/连接参数在忽略目录，暂存区空、无commit/push。

提交草案（未暂存或提交，需具体授权且依赖前述离线库阶段）：

```text
feat(riscv64): read VirtIO blocks with bounded DMA ownership

Add a reserved page-aligned DMA arena and tracked bounce buffers for one
512-byte request. Use nonblocking VirtIO reads, checked clock deadlines
and transport IO fences. Retain the driver, queue and unconfirmed request
to shutdown, reject reopening, and refuse insufficient budgets before
submission. Keep device memory inaccessible from user mode.

Validation: dirty source ab661d44… in run.iqYG0yze/run.ADz5YLxp;
104 host tests, dual-arch Clippy, normal/no-device/budget/unconfirmed-timeout
probes, six RV upstream checkers, 46 QEMU passes plus 2 LA NX XFAILs,
user/nested regressions and restored default dual-arch builds.
Limits: 64-page arena, one device, polling, retained queue/driver resources;
no reset/hotplug, writes, filesystem, LA PCI or modern-transport acceptance.
Timeout injection withholds confirmation; it does not prove hardware failure.
MiniMax implemented and tested; Codex reviewed code, raw bytes and logs and
authored docs. Third-party sources and AI scope remain attributed.
```

下一步先实证候选ext4的只读挂载/文件读取和错误边界，再决定集成；不能直接把库mount中的修复/日志回放写操作带入只读盘或当前内核。候选阶段不影响以上已验收代码。
