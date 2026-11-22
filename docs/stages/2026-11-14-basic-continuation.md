# 2026-11-14：基础测例目标接续

## 2026-11-19 最新状态

进程前置后续：拥有型UserContext/UserEvent已可真实让出与恢复，64整数槽/SP0/载荷透明、重复yield原预算到期后继续、核心六例/用户/nested通过，见design/user-context.md。该阶段仍只有一个runnable，不将其写成fork/wait完成。WSL启动失败后以同授权服务器native通道验证，临时受限身份清理，未重启WSL或恢复AgentHub，见native-transport.md。

稀疏读取后续已验：run.d1FzXeBv与run.mn9sHEkL同c1fcea16…，211项、真实带洞字节三方相等、32项全部进入U。clone从未运行变成明确进程调用失败；当前6支持通过、24失败、1fault、1unsupported，原checker全过7但不扩张机制声明。目录/坏extent/I/O与未实现格式仍错误，含32位回卷修正；见design/ext4-ro.md。下文未运行clone是修复前状态，LA/LTP/平台仍未完成。

默认make all已接配置组启动、组协议、预算与串行回收；同511dae58…源码通过实际两组六例、设备组合/双启动和过滤空缓存交付构建。32项首轮有6机制通过、23失败、1fault、1未运行（clone稀疏文件）、1原checker通过但未知调用存在（exit）；原checker全通过7不当作7项语义完成。LA0/32，无LTP/平台成绩。设计/命令/日志/失败与下一步见[启动计划](../design/boot-plan.md)、[完整清单基线](../basic-baseline.md)，后文“默认未接/其余未运行”为此前状态。

最新：可选suite的RV执行预算已实跑，普通/用户SP0死循环由真实timer中断结束，60秒轮询sleep在预算到达后安全退出，随后六原checker通过，页/堆/live恢复。最终run.VabeWYr6/71fd8531…，原入口兼容及用户/nested探针分别记录于[执行预算](../design/watchdog.md)。仍无正式默认入口、调度、LTP或LA用户态，官方不同通过项不变；下文“无程序超时”是此前阶段状态。

后续直接推进：可选disk-suite在同次启动中先拒绝坏ELF、回收真实非法指令故障，再运行六例并通过原checker，页/堆/live逐项一致；原/init及initrd六例保持。run.rMBZALQE/1feb49d0…与兼容run.mm7aUl65/6fde99f8…详见[串行入口](../design/disk-suite.md)。另已完成过滤隐藏路径、空target的双架构feature/默认离线交付构建，run.OgP6kmos/98070c2c…及原缺登记输入失败见[交付构建](../delivery-build.md)。仍无正式默认测试盘入口、程序级抢占超时、LTP或LA用户态，不改变RV6/32、LA0/32的通过计数。

用户已授权Codex直接实现与服务器验证，不依赖MiniMax；AgentHub原uncertain任务保持暂停。Codex追回df30da0b…磁盘六例日志，逐字节核对62个内核/适配文件并重跑原checker，六例均通过；完整smoke中途停止、最终状态未知，不能宣称统一收口。另实现分层运行器并实跑core六例、getppid失败后write继续、失败选择和超时。当前RV通过6/32、getppid失败1/32、其余25未运行；LA0/32，无LTP。细节与提交草案见[测试循环](../testing-cycle.md)和[首次提交验收](../submission-readiness.md)。尚未暂存/提交，早期段落为当时状态。

## 范围与完成条件纠正

此前 AgentHub run `c6e1438a-9450-4be9-8dc4-049c5cc9dddb` 被 Codex 指挥方过早标为 completed。实际完成的是单个 write 的服务器执行里程碑，原用户的基础测例目标尚未整体达成；该状态判断有误，不能通过把目标缩小为一个用例解释为整体完成。旧运行/失败/源码证据保留，不修改历史记录或重发其已保存回复。

用户明确要求继续执行后，使用同一聊天/项目和既有完全访问范围，经标准预览流程启动接续 run `e9299216-4361-45b5-8288-e13f03f0b924`（session `e35282a9-b412-4cb8-92d8-2d6d383cdb2a`）。原项目路径和执行器 MiniMax 不变；提交限制不变，主指挥负责架构审查、文档与提交草案，具体 commit 仍需范围授权。接续通过 `agenthub_wait_event`，旧定时任务保持暂停。

接续目标以固定官方 run-all.sh 的全部**32项**为清单：优先 RV 全部实跑，再做 LA 对等能力与实跑；两架构逐项通过原检查器并完成源码/证据/文档审查后才可结束总目标。原预览和早期材料写“31项”是计数错误；Codex 直接重新计数脚本确认32，下面表格实际也列了32行。纠正的是固定集合的计数，不改变“全部固定套件”的目标或授权范围。单个/少量用例、阶段回归或轮次/时间结束只记阶段进展；真实阻塞按原流程报告，不标假完成。

## 接续时基线与清单

测试版本 `8b58dd16d26d30f7c74d48d5832d870d3051b703`，以下名称和顺序由 Codex 直接读取固定快照 run-all.sh；目录中额外 test_echo.c 是辅助程序，不擅自增加套件项数。接续时基线为 `7b6965e` 的未提交工作区，归档 `230534ee86cafa99a742cc88a1868967e6664198b1f9b70f9a29ad6108d06043`（run.YAr1ptH0），当时只有 RV write 通过。下表随新证据更新；LA 没有用户态执行证据。“未运行”不是已经执行失败。

| 官方项 | RV 状态 | LA 状态 |
| --- | --- | --- |
| brk | 适配 C/initrd：原 checker 3/3、退出0；有界回滚修订已审 | 未运行 |
| chdir | 未运行 | 未运行 |
| clone | 未运行 | 未运行 |
| close | 未运行 | 未运行 |
| dup2 | 未运行 | 未运行 |
| dup | 未运行 | 未运行 |
| execve | 未运行 | 未运行 |
| exit | 未运行 | 未运行 |
| fork | 未运行 | 未运行 |
| fstat | 未运行 | 未运行 |
| getcwd | 未运行 | 未运行 |
| getdents | 未运行 | 未运行 |
| getpid | 适配 C/initrd：原 checker 3/3，退出0；run.DtiW4Fe4 | 未运行 |
| getppid | 未运行 | 未运行 |
| gettimeofday | 适配 C/initrd：原 checker 3/3、退出0；run.JiE5Jdm8 | 未运行 |
| mkdir_ | 未运行 | 未运行 |
| mmap | 未运行 | 未运行 |
| mount | 未运行 | 未运行 |
| munmap | 未运行 | 未运行 |
| openat | 未运行 | 未运行 |
| open | 未运行 | 未运行 |
| pipe | 未运行 | 未运行 |
| read | 未运行 | 未运行 |
| sleep | 适配C/initrd：原checker2/2、退出0；1ms/1s探针及最终回归已审 | 未运行 |
| times | 未运行 | 未运行 |
| umount | 未运行 | 未运行 |
| uname | 适配 C/initrd：原 checker 2/2，退出0；run.yJZ5GzQC | 未运行 |
| unlink | 未运行 | 未运行 |
| wait | 未运行 | 未运行 |
| waitpid | 未运行 | 未运行 |
| write | 适配 C/initrd：原 checker 2/2，退出0 | 未运行 |
| yield | 未运行 | 未运行 |

当前依赖方向：身份/时间/系统信息/用户堆的有限语义 → 更小的无文件用例；进程与调度/clone/fork/wait → 相关生命周期用例；块设备/文件系统/FD/execve → 路径/文件/管道与整组执行。它是设计推进顺序，不是由测试名称硬编码返回值的清单；具体语义仍需按上游程序/ABI与真实错误确认。

首个任务 `c347b55f-5c46-5ca9-99fc-ae1b6f6a85bc` 只推进真实单任务身份与官方 getpid。Codex 已读 getpid 与 getppid 的源/检查器：后者要求正父PID，但当前没有父用户任务；不能为过测例捏造父ID，因此先不宣称支持 getppid。后续用进程关系和生命周期实现，而不是把检查器接受当成语义正确。

## 证据规则

每阶段记录新的实际源码 SHA/dirty、固定镜像/命令/feature/profile、测试源和 ELF/磁盘摘要、原日志与 checker 结果；复核通用语义、页表/用户拷贝/陷入/回收。MiniMax 执行代码与服务器验证，Codex 直接审查后定稿文档。不回退既有改动、不暂存/提交、不把原日志/二进制/凭据/第三方测试源放进 Git。新证据到达后更新逐项状态，并保留本接续时清单及差异，不凭旧快照给新增功能记通过。

## 第一阶段：身份与 getpid（RV 2/32，LA 0/32）

MiniMax 增加有界 TaskTable/ProcessIdentity，并在 ELF 运行前分配/发布，运行结束撤回/释放；SYS_GETPID 从当前身份读取，不硬返回常数。67项宿主测试/check 在 run.jopFwSmg；官方执行run.DtiW4Fe4与完整smoke run.LdiWlBAJ的dirty归档同为 `7250a42b77e300d453ec8f6a007f73049b205417e9a4c892e31201c3f2278daa`，基于7b6965e，状态0。write原checker2/2、getpid3/3，内核分配值与程序观察一致，退出0、live processes归零；原46/2及user/nested保持。check是另一份含脚本差异的快照，不能称这三次全部同SHA。

Codex直接检查源码、元数据和任务日志，认可这两个用例的实际执行；但进程表父退出逻辑不能作为已验收通用语义：选最小PID非直接子女当reaper，A→B→C时退出A可能让B/C成环，也不能由最小PID推断最老进程或Linux init等价。后续任务先修该问题并检查父链无环；未实现真实父用户任务前getppid继续不实现，不能为通过checker捏造父ID。

任务 `fae769d5-aafa-525c-a74f-0f3a53f8969a` 同时在独立范围推进uname：完整390字节ABI、NUL/余字节和用户写权限语义，官方checker只看前缀不能代替这些验证。父关系修复和uname尚无本阶段新验证结论，不提前记通过。当前还剩RV30项、LA32项未运行，整体目标仍进行中。

该任务达到900.5秒单轮上限，监督器确认停止，没有完整成功报告。Codex直接检查遗留源码和取回产物：父退出已改直接孤儿parent=None；uname结构与用户拷贝已存在。run.3ZW69kNs官方三项实跑通过，但旧probe checker在新增每轮一次成功uname后仍假定原退出次数而失败；run.Cf6vAC2Y（dirty归档`3f4d9dd22a80d151fce26f3935fb34bae0d76a2659f8b79fe29aa651f54df50b`）修正后官方三项和三轮七场景/nested通过。没有把该业务阶段因监督超时自动记成通过，最终同快照完整回归仍需核对。

Codex另发现uname版本硬写1.0.0与Cargo项目版本不一致，要求从实际版本来源派生；任务603b8a62-af11-5d99-b22e-782f794f5801只做这项最小修订与最终验证，不新增机制。超时前的实跑结果和检查器错误保留，不把较早快照移记到修订后的版本。

## 第二阶段已审：RV 3/32，LA 0/32

最终run.yJZ5GzQC（check+官方三例+默认makeall）与run.zbGRSf65（完整smoke）同dirty归档`ba780e31a1fa81a1f4ac3045dea12d213c36d1b519ab276614f08eabc6050dfe`，状态0。76项宿主和双架构Clippy，原checker write2/2、getpid3/3、uname2/2，真实退出0、live身份清零及帧261044→261044；标准46/2、新user两profile（三轮七场景、两定向项）和nested通过。uname产物摘要`3437b5f7597457b24eb62ad62e9bc417e01b5e1807e762b4315cb47f27a4f3af`，源/适配C不变。

Codex直接核对元数据/日志、TaskTable无环回归与uname结构/拷贝代码后接受此阶段；未重新执行服务器测试。源码与测试覆盖见design/task.md、design/syscall.md。LA依旧0/32，RV其余29项未运行，总目标继续。

MiniMax报告对NOBITS的解释另作纠正：ELF运行内存由PT_LOAD的filesz/memsz定义，不要求另按section清零；当前新帧先清零再复制file范围，是尾部BSS的机制。uname的section图景不能证明所有尾部归零边界已验证，也不能据此声称机制缺少“通用NOBITS规则”。后续按程序头实证，不引入section装载特判。

下一任务c1fee6fc-8d0d-5396-80ec-8e6fa6d84590推进真正用户brk：状态、用户RW/NX映射、增长/缩小/回滚/TLB后释放与原checker，不能仅返回两次+64。尚未验证，不记通过。

当前可审阅提交草案为`feat(task): track user process identities`与`feat(syscall): report uname system information`，正文应分别引用身份无环修复/序列化与用户指针、实际快照/通过口径和当前单核无fork/wait/LA用户态的限制。两者依赖既有未提交基础成果，正式划分/提交须具体授权；未暂存或提交。

## brk已有实际结果，内存机制仍在复审

run.P1SNVCLM（check+官方四例）和run.ZsIMf7G0（完整smoke）同dirty归档`07eb91c7479655f2643d5d15509d3365ccd21235569b27268aae5783525881c5`，状态0。报告转录SHA末尾与run.txt不符，以Codex直接读取的上述元数据为准。write/getpid/uname/brk原checker为2/2、3/3、2/2、3/3，真实退出0、身份清零、帧261043→261043；76项宿主、标准46/2、新user两profile（三轮九场景=27次及两定向项）、nested通过。brk产物摘要`d7a48e4e70f8c7ad7f91b26a9fc78439c966000f538049c4fded1c86fc471c25`。

brk已有真实RW/NX页、跨页读写/新页零、非法请求不改变break/旧内容、缩小后实际store-page-fault等证据；不是仅增加返回地址。但Codex直接检查失败路径，发现set_break回滚后syscall提前返回，未flush和释放retired；unmap错误被忽略后仍转移帧；set_heap可覆盖旧heap、边界未在初始化层自身约束；retired释放的flush前置仍是safe接口，表页push也可能不可失败分配。这些不由普通四项通过覆盖。

任务73d867e6-4169-5951-809f-78818eb49d64聚焦修正，并要求部分成功映射后分配失败的受控注入验证、失败/成功均遵守unmap→实际flush→释放，防反复失败积累。不宣称注入为真实耗尽整机RAM，空中间表保留至空间销毁需如实说明。当前只认可RV四项已有实跑，brk机制验收待修复；总目标仍未完成。

raw brk语义还需与测试库文字区分：Codex已直接读上游lib/syscall.c，其brk包装直接return syscall，而不是本实现注释所称“上游包装失败转-1”。调用返回当前/新break的机制方向正确，源码说明须按真实库和raw ABI核对，不能引用错误注释作规范。

修订任务73d867e6…监督器900.8秒超时并确认停止，未产生成功报告。但Codex读取到其已取回的run.F1khXSxA（check/官方四例）与run.PAXuK2en（完整smoke）均Status0、同dirty摘要`a18db233173de19af077455113a8d484244b2fcb7faa18b44181432679ed6bb2`；并直接审查HeapChange/unsafe释放/错误移除/容量/测试预算源码及user checker JSON。原四项与76项宿主/标准46+2/新三轮十场景及nested通过；修订分支已覆盖所指出的有限安全边界，因此接受已观察到的brk阶段，不把监督超时改写为成功。下一任务起始仍核对运行后源码有无差异。

当前RV4/32有官方实跑证据、LA0/32，其他28/32与32/32未运行；总目标继续。设计与实际覆盖见design/brk.md，提交草案`feat(mm): implement bounded user program break`须披露有界资源、空表保留、受控注入与真实快照，不用普通checker通过替代失败路径证据。

下一任务520b9fd3-9225-5ca3-86d6-600c90d1314a只推进DTB时基与gettimeofday：读取真实timebase-frequency与RV time CSR，不把测试延时循环次数当硬件频率，不宣称未同步RTC的时间是当前UTC。尚未验证，不记第五项通过。

## 时钟阶段已审：RV5/32、LA0/32

run.JiE5Jdm8（check与官方五项）/run.FrCcUk1d（完整smoke）同dirty归档`0d9162fa9fe4d9691f348fa17879ca4365690ac62acc9ce6c597f8fda1a81772`，状态0。83项宿主和双架构Clippy，官方第五项gettimeofday原checker3/3，前三/堆原断言保持；实际DTB时基10MHz，elapsed ticks换算而非虚构时间，退出0/身份/帧回收。标准46/2、新三轮十一场景及两定向项/nested保持。新ELF摘要`a4a15434c5312193be3cb12f76ff1e51d51d84d8484088fa63319add9c385caf`。

Codex直接审查时钟/DTB/syscall源码与元数据/日志后接受当前有限实现；RTC未驱动/未校时不等于硬件不存在，epoch是软件初值。time_t极端范围、初始化注释正误和后续等待语义列入下一任务，不凭elapsed时间声称现实日历时刻准确，详见design/time.md。当前剩RV27项和LA32项未运行，总目标未完成。

任务9e77e1b4-4f34-5a0c-a5ff-fa9745b155d6仅推进nanosleep/官方sleep，复用真实时钟、校验timespec与溢出。当前没有调度器，可用单任务轮询截止作为临时机制，但必须披露CPU占用，后续多任务需替换为阻塞/唤醒；尚未验证，不记通过。

## 2026-11-15接续：nanosleep尚待收口

事件等待保留的报告显示，上轮9e77e1b4…已于11月14日触及901.3秒单轮上限、监督器确认停止，未有成功报告。11月15日Codex接续时直接检查遗留源码及run.UIDsLMue/run.Cu95lq4R，两者dirty归档`d788de8369c6d3ad379aa430c37e679f51f0e3af42f0fe3a634535e787876a49`相同：前者格式/check（87项宿主）状态0，后者官方六项含sleep原checker2/2及exit0后，user-probe因mul要求Zmmul而构建失败，整体Status101。不能把官方段通过移记为完整阶段成功。

Codex还发现探针gettimeofday写入data页后只重置nsec，没有把req秒数清零，会把启动经过秒数变成睡眠时长；当前快机偶然秒数0不能作为前置。任务b652acf9-6afb-5cb5-af92-a3c6d6944fe6仅修这两点和Timespec有效值边界，使用跨秒正确的I指令测量或本目标支持指令，不扩全局ISA/FPU，并冻结后补完整回归。当前已审5/32，sleep有单次实跑但阶段待审，LA0/32，目标继续。

官方库get_time的单位已直接核对为毫秒（低16位秒数×1000+usec/1000）；官方sleep(1)虽请求一秒，却只用差值>=1毫秒判断。这是原checker覆盖的限制，必须另有真实deadline机制/定向测量，不把这条弱断言声称为已严格证明一秒误差范围。成功不访问rem、无信号EINTR及单任务CPU轮询的限制需要如实记载。

## nanosleep收口已审：RV6/32、LA0/32

任务b652acf9…监督器确认正常结束，报告d2a63db1…；Codex直接复核time/syscall/探针与日志。run.nCsKV6FU命令为 `make check && bash scripts/official-basic.sh write getpid uname brk gettimeofday sleep && bash scripts/official-run.sh write getpid uname brk gettimeofday sleep && make all`；run.OA1J1wbu为 `make smoke`。两者dirty归档均 `8d758ea6b454ff10cd9f39e54fbd2d977f2666b9dce2668cf1d45a16b2f02e7d`、基线7b6965e、固定镜像/工具链/资源不变，Status0，默认双架构ELF恢复。

88项宿主/双架构Clippy，六例原checker依次2/2、3/3、2/2、3/3、3/3、2/2，真实exit0/live身份0及帧261041→261041；sleep ELF摘要 `c730dff87b06dc0c26ec1426549c86cc0263ff3c23abfed6af36092fb348f039`。完整smoke标准46通过、2 LA NX XFAIL；RV debug/release用户探针各三轮十二场景36/36、两定向项和nested通过。证据在 `logs/remote/run.nCsKV6FU` 与 `logs/remote/run.OA1J1wbu`，不入Git。

有符号timespec、u128向上取整/截止溢出、统一用户拷贝、至少1ms/1s测量与请求字段重置均已审。单任务轮询适合当前无调度器的有限需求，代价是占CPU；不宣称阻塞/省电/信号。报告与探针注释把mul失败解释为rv64imac缺乘法扩展不正确，目标包含M，实际global_asm feature原因未证；已要求只修解释，保留失败记录。机制与取舍见design/time.md。Codex未重跑服务器，不把AI工作写成开发者已独立掌握。

当前26项RV与32项LA未运行。任务32aa8a94…先核对设备入口、可复用库版本/许可证与DMA/页表/失败回收方案，再分阶段推进只读块设备/ext4/FD。它是设计输入，尚无块读结果；文档由Codex定稿。

提交草案（仅文字，未暂存或提交）：

```text
feat(syscall): implement clock-based nanosleep

Add signed timespec validation and checked, rounded-up tick deadlines.
Use the DTB-derived counter for single-program polling waits and reject
invalid pointers, durations and overflows. Tighten signed timeval bounds.
Fix the probe request reset and measure millisecond and second waits.

Validation: dirty snapshot 8d758ea6… in run.nCsKV6FU/run.OA1J1wbu;
88 host tests, dual-arch Clippy/build, six RV upstream checkers, 46 QEMU
passes plus 2 retained LA NX XFAILs, user probes and nested-trap regression.
Limitations: CPU polling, no scheduler/signals/RTC synchronization/LA user
path; upstream sleep assertion alone only checks one millisecond.
MiniMax implemented and ran server checks; Codex reviewed code/evidence
and authored documentation. AI use and failures: docs/ai-usage.md.
```

正式提交仍依赖既有未提交基础与时钟阶段；用户尚未授权这次具体范围，草案不代表已存在commit或暂存许可。

## 块设备前置盘点与根因边界

任务32aa8a94…完成两处注释纠正和设备/依赖盘点，未实现驱动。其额外运行run.yYueH5xf为make check加用户探针、Status0/dirty归档1202330b…，原任务本无需为注释重跑；该运行不冒充上阶段六例同快照。Codex已核对两处实际注释和元数据。

Codex审阅实际库与项目代码后，否定“DTB无version所以legacy”“sector0是ext4超级块”“MMIO不在用户窗口”“vendor必须复制到.cargo”等推论，并保留旧材料参数与实际平台的区分。当前选择先做受限RV设备发现和只读标识，验证版本/页表隔离，再审MIT候选库的DMA及有界等待。没有批准搬入整套参考OS或新增GPL文件系统依赖。设计理由与待验门槛见design/block.md，任务fbd21416…尚未交付，不记块读通过。

## 发现探针首轮：有真实观测，机制复审未过

fbd21416…正常结束，已实现FDT候选/只读寄存器与映射隔离。Codex直接读取67794bd4…三份run.txt/task.log及带盘/无盘日志：96宿主、原46/2/新探针保持，默认真实v1 block id2，八窗口用户U0/AlreadyMapped。没有读扇区；v2选项无效，仍未证明。

源审发现ranges缺失/祖先传播、宽泛候选与脚本打印错误仍成功等问题；1830cc12…先修复后复审，不启动依赖它正确性的DMA。取回环境证据只证明该机器/该配置的DTB，不能推广“所有LA必须modern”或“RV MMIO从PCI dma-coherent自动继承”。具体失败与修订门槛见design/block.md。当前RV6/32 LA0/32，无新官方项，未提交。

## RV设备发现阶段已审（官方计数不变）

a4d56148…最终复审收口，run.Z7doFVeF/run.u8E0rXnF同dirty归档6410faa00ee60c5a1fce846c737678f98be920c5b525a7c409acf099b74f61b0，带盘/无盘严格探针与默认双架构构建通过；104宿主/双架构Clippy在独立65ac678c…快照run.o51iNvSH。不声称这轮重跑旧smoke/六例或同SHA三份。Codex直接核对FDT双声明/固定总线、完整Mapping比较、帧回收、strict checker及日志；认可有限发现能力，v2/队列/DMA/扇区读取仍未测。设计和提交草案见design/block.md。

下一任务10884e85…仅锁定MIT VirtIO库最小离线闭包并给HAL具体方案，审查后才启用DMA；不会搬入参考OS骨架或直接选择GPL文件系统。当前RV6/32、LA0/32，总目标继续，无暂存/提交。

## 离线VirtIO库阶段已审

10884e85…引入11个可选依赖，固定服务器run.rPrgr9sh（dirty归档8afaad852e829a0e04135d938dd8616dbada94530900eec97f583f936cd260b3）feature104宿主/双目标Clippy/双构建、默认双产物恢复通过。Codex直接读取构建/配置/lock，并独立哈希695个登记源文件无不符，许可证清单由Codex定稿于references。没有驱动实跑、DMA或新增官方项；本地checksum一致性不冒充外部发布真实性。

HAL建议中的“临时数组导致req必悬垂”“专用静态arena自动不需Sync论证”“RV树没有PCI”等解释已据实际库源纠正。f55daa02…推进有界arena/bounce/单请求只读与完整超时保留，源码/日志待审。无暂存/提交，RV6/32 LA0/32不变。

离线依赖提交草案（未暂存/提交）：

```text
build(deps): vendor optional VirtIO driver dependencies

Lock virtio-drivers 0.7.5 and its eleven-package offline closure with
original licenses and checksums. Add an optional compile-only binding.
Keep source replacement in non-hidden config and restrict static kernel
rustflags to bare-metal targets so host proc macros link correctly.

Validation: run.rPrgr9sh, dirty source 8afaad85…; 104 feature host tests,
dual-target Clippy and feature/default builds. Codex independently checked
695 registered source file hashes against local manifests.
No device/queue/DMA operation, smoke or official-case rerun in this stage.
MiniMax integrated and tested; Codex reviewed and authored docs. Third-party
sources remain attributed in docs/references.md; no claim of authorship.
```

首读实现轮f55daa02…监督900.4秒超时停止，无完整报告。Codex直接检查同5f27d972…的run.jJ5siWoq/run.WBfwoZyo与原文件，独立确认0/2/7/0四次512字节一致（fixture de7c9b9f…）、越界未提交、无盘正确；原读证据保留。源码仍有Stuck对象Drop释放pending DMA、share0发布、漏indirect预算、猜时基、返回dangling等缺口，90fcfe04…先修这些，不能以正常读通过宣称错误路径安全。详细数据/命令/限制见design/block.md；RV6/32、LA0/32未变。

DMA修正90fcfe04…已经实际落地，Codex复审Drop显式保留/一次claim、share不返回0/四份预算、提交前deadline和完成分支后，认可有限正常路径。最终正确run名o34Nc6zB、dirty8722ec47…，字节读取与无盘/边界及默认双构建通过；104项check为另9ddfb47e…归档aqIR870I。受控超时/预算尚未执行，a5fa6461…只补必要门槛再收口，不将原成功移记为错误路径通过。

## 块读阶段统一验收

Codex直接复核run.iqYG0yze/run.ADz5YLxp同dirty归档ab661d44fe1891765746a631e6578f5fd14cd190735fabe96cb2a006ca68773a的源/日志：104宿主、四block模式、六例原checker、46通过/2 LA NX XFAIL和user/nested、默认双构建均通过。固定256KiB arena、单请求512B、正常queue/driver到关机保留；受控未确认完成Drop保持6页5记录及heap3allocation不变，预算不足提交0。QEMU不是实板，注入不证明设备挂死；无ext4/磁盘ELF/LA PCI。完整命令/失败与Conventional Commit草案由Codex定稿在design/block.md，未暂存提交。

两个新脚本失败（外部源错误排除、validator缺本地config）已保留且重新冻结复验。当前RV6/32、LA0/32，总目标继续；任务0802fa18…先用自有ext4盘检验候选只读语义及许可证/版本/缓存范围，不重复内核回归，不修改已验收块读。

## 文件系统候选：否定不适合的集成方案

任务0802fa18…只做宿主候选实证，run.7vsygJb6/dirty98e86678…实验Status0。Codex直接读日志与mount源码，确认count/guard只读路径均panic、overlay才读12KiB成功且原盘不变。原失败/许可文本缺口保留；没有集成内核或新增官方项。

主指挥拒绝将overlay+catch_unwind作为下一步：当前panic=abort，宿主可用路径不能据此移植内核；overlay只吸收不必要挂载写，并未解决错误/恢复/校验。决定先做无写接口有界ext4读取层，4dcb787e…仅超级块/根inode/根目录枚举。结构与取舍由Codex定稿于design/ext4-ro.md，写能力及完整ext4另审。内核块读原ab661d44…未改，故不重复无关回归；RV6/32 LA0/32不变。

ext4初版4dcb787e…真实根目录枚举已发生，run.bKZUwoBj/26bcce46…有126宿主/实际5项根目录与32请求证据，盘23158bfb…前后不变。Codex源审发现过宽特性容忍、虚构dirdata零尾、rec_len0绕过、未验证inode号及公开几何/错group等问题，拒绝机制验收并派47414029…收紧；不将官方计数增加，仍RV6/32 LA0/32。具体边界见design/ext4-ro.md。

ext4修订run.aLocScQ8/dbafde75…的147项/单块根枚举由Codex核对，但多块checksum尾、unused记录及INDEX语义仍需修。7f37f792…将以实际>=2块线性目录及对应边界证明修正；未推进依赖其正确性的文件读取。细节见design/ext4-ro.md；官方计数不变，无暂存提交。

## 有界ext4目录格式已审

最终run.qwm74zKo/b01fa916b652712bf1f5b2f2a616f226ba1dd425c05fe97b15d73faecf85fe4d支持158项、真实3块/505条目录、56请求、盘456fa308…不变及默认双构建。Codex直接复审记录链不能吞tail、私有几何/FS范围、unused/HTree语义后认可有限阶段；CRC/路径/文件/ELF/写/LA未验收。完整设计/命令与提交草案见design/ext4-ro.md，未暂存/提交。4170c5cd…正在做只读路径及文件跨块读，不新增官方计数，仍RV6/32 LA0/32。

文件初版run.l1FaGL4Z/9cf9aba9…已实跑188宿主与13568字节文件；Codex独立比较内核输出/宿主原文/debugfs dump相同。但'/regular/.'绕过NotDirectory、Node未绑定卷的问题须先修，ca78169c…聚焦处理并补真实嵌套目录，尚不进入磁盘ELF。官方RV6/32 LA0/32不变；无暂存提交。

只读路径/普通文件阶段已审：Codex直接读run.Z0ze51Lf/0e2739ad…的194项/真实嵌套和字节日志及身份/目录前置代码，确认先前dot/owner缺口已修；provider中途错误与跨卷拒绝范围单列。设计、实际SHA与Conventional Commit草案由Codex更新于design/ext4-ro.md。1fd794f2…正在接入共享字节loader与磁盘/init官方write，尚未记成功；官方RV6/32 LA0/32，无实际提交授权。
