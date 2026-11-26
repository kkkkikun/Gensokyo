# PIE、解释器、命名空间与启动向量

2026-11-26（Phase 1a）：基于既有的 `parse_image_from` 与单页 `4 KiB` 流式读路径，将磁盘入口（[disk_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_elf.rs)）和 `execve`（[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)）的主 ELF 读取统一改为 [user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs) `ImageSource::File` + `run_file()` 直接流式写入用户物理页帧，移除整文件 `Vec<u8>` 堆缓冲（传统 initrd `user-elf` 保留 `ImageSource::Memory`），使主映像与动态解释器共用同一块 `4 KiB` 暂存页；同步将流式文件上限扩至 `MAX_STREAMED_PROGRAM_BYTES = 16 MiB`、双架构 `MAX_STARTUP_PAGES` 提升至 `2048`（`8 MiB`），以接纳官方盘最大 `5.89 MiB` / `814` 页的 `busybox`/`lua` 静态 ELF。详情与验证见[流式主 ELF 阶段记录](../stages/2026-11-26-streaming-elf.md)。

2026-11-26，LA64 glibc LTP 组可在启动栈提供原盘库目录的 LD_LIBRARY_PATH。boot 和 exec 复用同一参数/环境编码，未配置的启动路径继续采用原语义。[双架构验收](../stages/2026-11-26-dual-candidate.md)

后续的解释器实现与证据见[有界分段读取设计](elf-interpreter-reads.md)。以下保留原阶段历史布局和验证边界。


后续[私有VM事务](vm.md)已接入真实匿名/文件私有映射、保护与解除映射；相关用户/内核探针通过，原盘TLS是否越过及后续缺口仍以新实跑为准。下面保留本阶段末的mmap缺失反证，不用新probe直接改写原盘结论。

2026-11-20。真实原盘66个ET_DYN装载尝试全部被静态门拒绝，因此此阶段直接补真实输入的共同装载机制，而不是修改官方ELF头、跳过PT_INTERP或扩大源夹具计数。仍未达到可提交验收，最终进展以原盘实跑和匹配checker为准。

## 解析、布局和回滚

`elf::parse`保留静态检查接口；新增`parse_image`要求明确Static/Main/Interpreter角色。DYN在检查前按布局器给定bias重定位段虚拟地址与entry，文件字节保持原样；EXEC保留固定地址。低地址LOAD0映射到正bias后，零页仍不映射。主PIE暂放0x01000000、解释器PIE0x20000000，明确非ASLR；每段文件范围、对齐、权限、用户窗口/栈保留区和页面冲突仍验证。

PT_INTERP必须唯一、绝对、有界且准确NUL终止，嵌套解释器拒绝。PHDR从实际覆盖完整表的LOAD计算，声明的PT_PHDR必须一致；有解释器时必须提供真实可读映射的程序头地址。动态主映像若不带解释器，当前未实现static-PIE自重定位，明确拒绝；动态解释器由其自身执行重定位，内核不擅自复制链接器职责。

主程序和解释器均在分配用户空间前完成读取、验证、页数/重叠计划。解释器从当前真实文件服务按其声明路径读取；不存在、类型/大小/格式错误不被当作成功。两者映射到同一拥有型Space，失败由Drop回滚；不发布半成品PID。总初始页数上限仍64页，包含16页栈；heap只取主映像之后的空隙并避开解释器和栈，kernel U=0/W^X约束不变。

## 可审查的目录视图

原盘根只有musl/glibc等，解释器实际是普通文件`/glibc/lib/ld-linux-riscv64-lp64d.so.1`，137216字节。非隐藏boot-plan增加通用`bind`/`bind-optional`目录绑定，当前配置将`/lib`暴露为真实`/glibc/lib`；没有依据程序名、目录标签或期望输出改变返回值，也不写原盘。

`ReadOnlyNamespace`在同一卷上持有最多8个绑定，source是后端物理路径，故无递归绑定解析；重复/非规范/根绑定拒绝。optional只忽略NotFound，类型/格式/IO错误保持。逻辑路径逐组件验证目录后再处理dot/dotdot，离开绑定目录返回逻辑父目录；`/regular/..`仍NotDirectory。FD保留逻辑路径和真实Node，metadata/data仍由卷身份校验；目录列表加入真实绑定目标inode的可见目录项。这是只读启动视图，不是mount(2)、可写VFS、chroot或symlink支持。

## 初始栈与入口

映射64KiB RW/NX栈，SP16字节对齐；argc1/argv0、空envp后提供有界auxv与AT_NULL。ENTRY/PHDR/PHENT/PHNUM属于主映像，BASE为解释器重定位调整；真正的初始PC取解释器entry，解释器负责转移到AT_ENTRY。EXECFN指向实际复制字符串，PAGESZ4096、根凭据/USER_HZ100是当前bootstrap策略。通过拥有型用户页写入和逐字节readback，不假定16页物理连续。

没有虚构AT_RANDOM、HWCAP、平台字符串或VDSO，也没有据ELF double-float标志宣称用户FP上下文已实现。缺少的启动/映射/TLS/FP能力须按真实解释器失败补齐。原静态CRT仍能读既有argc/argv前缀，旧单页layout函数保留纯测试接口。

## 已取得证据与尚未通过的部分

- run.d4e9654e：227宿主及默认双架构Clippy通过，包含PIE bias/phdr/字符串/角色、aux布局、绑定逻辑父/类型/真实Node/optional错误及parser边界；这不是用户程序执行。
- run.4f16b9e2：contest Clippy、真实PIC主映像/独立PIC解释器、缺失解释器回滚和默认双构建通过。真实输出先CHAIN INTERPRETER ENTERED再CHAIN MAIN REACHED；解释器检查实际ELF头、AT_PHDR/PHENT/PHNUM、AT_BASE/ENTRY/PAGESZ/EXECFN和SP，亲自跳转main。不是内核识别探针而直接打印；两项frames260958→260958/live0/HeapStats逐项相等。
- run.5fbf005d原盘：66个程序均真正进入声明解释器（初始PC0x200115a4），不再NotExecutable；随后全Exited127、资源平衡，上游判分仍未应用。unknown审计first66/last94，缺writev使动态链接器错误文字不可见。不能把装载成功或CLI0计为basic通过。

随后实现一般console writev66：冻结的iovec表按1024条上限核验，逐向量真实写入，空向量无用户数据访问、后续坏缓冲返回已写前缀、总量受MAX_RW_COUNT约束；没有成功常数兜底。exit_group94在当前CLONE_VM不支持/每进程单线程的模型等同终止本进程，保留fork子进程，不声称完整线程组实现。toy主程序覆盖空表/越界/坏表/成功前缀/正常向量写入和exit_group，run.d0516d01完整elf-check通过到最终保留失败的basic19/32；原进程/64槽/SP0、核心6、metadata/FD、227宿主及Clippy/双构建保持。

原盘再验run.4ca121cc取回真实`FATAL: kernel too old`，unknown0但66程序仍Exited127，不能记通过。直接读取原资产libc字符串确认Ubuntu GLIBC2.35，并对照2.35的dl-sysdep.c/dl-osinfo.h/riscv/configure.ac：它将uname.release转为Linux版本并比较，RV LP64最低4.15。旧设计把项目0.1.0填在此处，被误解为Linux0.1.0；这不是映射阶段失败。

当前将RV/Linux ELF人格的声明ABI目标与实际项目版本分开：release为`4.15.0-gensokyo-abi+0.1.0`，sysname仍Gensokyo，version仍实际包版本Gensokyo0.1.0，不借用宿主Linux信息、不宣称完整Linux4.15。它是全局ABI目标策略而非按测试/调用者判断，未实现调用继续ENOSYS。此前“release必须等于包版本”的设计被实际解释器语义否定，历史记录保留并明确修正，不能把新字符串解释为功能验证。

原盘run.4d6ceec2已越过版本检查，但66程序均在初始TLS分配前失败：`cannot allocate TLS data structures for initial thread`，unknown first48/last222，匿名mmap尚无实现。所有资源平衡，真实主程序仍无完成/通过；下一聚焦阶段是拥有型VMA/匿名映射及相关接口，而非绕过解释器。Root和匹配checker验收继续，未宣称Linux动态链接完整支持或原盘得分。

解释器清点初次run.0f7cd177因新run没有logs目录而脚本失败，修正创建目录后run.f0cf6225成功；原失败保留，未在本地仓库/服务器全局安装工具。新增AssetRun仅在固定项目已有run中按原发布digest核验并硬链接公共压缩盘到新run，原文件不改写，不接管原执行任务；恢复仍不重放driver。镜像、8CPU/16GiB/smp1/非特权/无网络和原凭据租约不变。

Codex直接设计、实现、源审、服务器验证和文档；前置框架涉及MiniMax。未暂存/commit/push/平台提交；开发者独立掌握程度未验证。最终SHA/命令/提交草案待本阶段相关验证齐备后定稿。

## 最终阶段证据（本阶段不等于可提交完成）

最终相关回归run.d4ee1b83，dirty源码归档 `256ae9a5cf4b1bce13e7628f4b35b05b3913e50c68f5c2a20ac5a3031a64bf4e`：`make check`/227宿主/默认双Clippy、contest Clippy、elf-chain、process-probe、resume-probe、initrd core6、metadata/FD与完整basic串行执行。所有定向/核心门通过，源夹具19通过/12失败/1fault、全32已执行；task1为保留已知功能失败，fetch0。原进程预算/孤儿/69子回收、64整数槽/SP0、目录/错误和两类装载回滚仍成立，未以新机制覆盖旧失败。

相同RV kernel `735aad5020cf9897c680460ce0dd372487c0ace0d289f76655d71342287e71a2` 用于最终原盘run.4d6ceec2，后者源码归档 `21212486cbdf35667a1eccda53625c7018a084a671327b2ff6d126894b5769c1`。两组66次全Exited127/TLS allocation失败，66条frame/heap/live资源全部平衡，raw SHA95973543…启动前后不变。task/fetch0是观察完成，不是判分。不同归档由脚本/材料差异分列；源码仍基于7b6965e的dirty快照，不冒称已提交。

Codex独立复核33条源夹具和66条原盘资源、原盘TLS错误66次、相同被测二进制和真实chain/向量前缀标记，摘要保留run.d4ee1b83/commander-audit.json。主要原件：该run的elf-chain.8ruxabhM、basic-baseline.qcTD1pPv等；原盘在run.4d6ceec2/logs/platform-probe.E9BKpwUg。未重跑无关完整smoke/过滤交付，LA仅构建，LTP/平台判分未执行，已知LA NX XFAIL不变。

前序源码归档也保留：227门run.d4e9654e=`3eba256dc02122c21eca9eb51d93156a588478a373fe734530702dbe1346ba39`；初次chain run.4f16b9e2=`1c6a3a7c634f6ea4abc5a56d6ea571c9bf015f28d186e0a4ce3aeacaeca62795`；解释器清点run.f0cf6225=`2005b28d9af0a5ab0dc5b6e93d3555468b676b6f57e4add9dfcf152a9f09baf3`；初次原盘解释器退出run.5fbf005d=`1de604f1ae682fbf054d0f1a0e20c21c7ea5eb9bee0b45efe77e7e74c920f99e`；错误输出轮run.4ca121cc=`9a413d945bbd072e767d8af348948c14b7fd1d4b3a654dcfcbe5ecb9f587e76b`。完整命令/工具链/镜像digest仍由各run.txt/task.log关联，原始日志和二进制不入Git。

提交草案（仅本逻辑阶段，没有提交授权）：

```text
feat(riscv64): load PIE programs through their real ELF interpreter

Validate explicit image roles, load biases and mapped readable PHDRs; plan
both images before allocating user pages. Enter the declared interpreter
with a checked 64KiB stack and main-image auxiliary vector, preserving the
unmapped zero page and transactional frame/identity cleanup.
Add bounded readonly boot directory bindings and general console writev,
including partial-vector errors; use exit_group for the single-thread model.
Separate the RV/Linux ABI release target from the actual Gensokyo version.

Validation: 227 host tests, dual default/contest Clippy and builds; real PIC
interpreter-to-main and missing-interpreter rollback, writev/error/exit_group,
process/budget, 64-slot/SP0, core six, metadata/FD and basic19/32 regressions.
Original official image: all 66 now enter GNU ld but exit127 at missing mmap
for initial TLS, with balanced resources; no original checker/score claim.
Retain prior kernel-version/diagnostic failures. No full smoke/filtered
delivery, LA user or LTP run. Codex designed/implemented/reviewed/tested/wrote
docs; earlier framework involved MiniMax. No full Linux4.15 ABI claim.
```
