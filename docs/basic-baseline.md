# 32 项 basic 的首轮默认启动基线（2026-11-19–23 历史归档）

> [!NOTE]
> **历史里程碑归档**：本文档保留 2026-11-19 至 2026-11-23 期间 RV64 `basic` 从 6/32 逐步推进至 25/32 的早期基线与负面证据。截至 Phase 39（官网 Run 22 `74aaec8`，2026-12-26），`basic` 在双架构 × 双 libc 四列均已实现 **`102 × 4 = 408 / 408` 全满分**（含第二块 VirtIO FAT32 `mount`/`umount`），最新成绩见 [官网成绩对照](performance-scores.md)。

11/23 Codex接手收口：真实所有权/权限/fcntl与SIGPIPE修正后，run.e240d2e7的原盘两个RV组仍各25/6/1，盘摘要不变、namespace heap回收；参见stages/2026-11-23-ownership-fd.md。不是沿用旧运行断言无回归；本轮源适配夹具未重跑，未产生新的官网成绩。

当前原始发布盘：run.07feaadf的RV musl/glibc各 **25通过、6失败、1用户fault**，新增pipe，原checker未改。剩余execve/getppid/mount/munmap/times/umount失败，mmap异常；源夹具本轮未重跑，旧24项不能当本轮源夹具25项。首轮pipe虽然真实传输/exit0，但cpid输出交错曾被原checker拒绝；完整修正/配额公平性和来源见[阶段记录](stages/2026-11-22-pipes.md)。不是官网得分。

2026-11-22最新：增量RAM命名空间已默认启用，源夹具和固定原始发布盘RV两组均 **24通过、7失败、1用户fault**。新增chdir/close/mkdir_/openat/unlink；原盘run.1abfef03由匹配发布版本原checker逐项验证，详见[阶段记录](stages/2026-11-22-root-namespace.md)。仍失败execve/getppid/mount/munmap/pipe/times/umount，mmap异常；无本轮官网分数、LA用户或LTP结果。以下19项等按历史快照保留。

2026-11-22最新：线程登记/退出清理已完成。固定pre-20250615原盘（run.33d22ddc）66程序均实际运行，两组各19通过/12失败/1fault；匹配tag原checker接受的19项现unknown0、exit0且资源平衡，不是平台得分。234宿主/双Clippy/用户与线程/进程/恢复/VM回归、源夹具19/32保持；过滤隐藏文件/空缓存离线双ELF构建run.765dfce0通过。LA官方0、LTP未执行；默认协议run.9ed8e4b2也通过（两组/空盘/无盘/双启动）；公开候选文件清单已审阅，尚未暂存或获准提交。见[线程阶段](stages/2026-11-22-thread-exit.md)。

以下较早记录按其阶段快照保留，不代表当前状态。

最新VM/启动熵阶段：静态源夹具最终run.2d9acdb9/4a6a5c22…仍19通过/12失败/1fault；真实官方原盘run.4cc0636b/29dc4445…已实际运行，按匹配发布tag原checker每组19/32接受。但因启动缺96/99，完整支持分类暂为19 unsupported/12failed/1fault（各组）；50个exit0含辅助，不能计25项通过。完整判定与原件见platform-image-audit.md；先实现真实登记/退出清理，再更新支持数。

## 元数据阶段新矩阵与原盘差距（2026-11-20）

源夹具最终run.6385fe8a/dirty `cb418c5d5e46914421df094511a9af34a5baa7607d7f59e3a8f3caef8b01b421`：**19通过、12失败、1用户fault，全部32项已执行，无超时**，新增fstat/getdents。19通过均原checker通过且unknown0，33条（含辅助）资源记录独立复核平衡；task1为保留失败、fetch0。具体真实metadata/目录边界和SHA见[元数据设计](design/file-metadata.md)。

失败12项：chdir、close、execve、getppid、mkdir_、mount、munmap、openat、pipe、times、umount、unlink；mmap仍真实用户fault。其余19为brk、clone、dup2、dup、exit、fork、fstat、getcwd、getdents、getpid、gettimeofday、open、read、sleep、uname、wait、waitpid、write、yield。当前是固定ref的静态构建适配源夹具，不是原盘或平台成绩。

随后首次真实官方预编译盘run.adadeec1：**两个basic目录共66个ELF装载尝试全被NotExecutable拒绝，实际进入U态0项，未应用上游判分**。抽取的12个核心ELF均为ET_DYN且带PT_INTERP，现有静态ET_EXEC验证器拒绝，原盘无改动。盘/版本/源ref与此前夹具不同，不能把19/32移作原盘通过。关键证据和下一优先级见[原盘验收](platform-image-audit.md)。

以下17/32等为前一阶段历史。

## FD阶段新矩阵（2026-11-20）

`run.2cd01048`/dirty归档 `ab2e8e0446a07c6e38b39b5cca29747b19e3846f5d25c4b45a047d42907c7cf9`：**17通过、14失败、1用户fault，全部32项已运行，0超时/未运行**。新增dup、dup2、getcwd、open、read，原进程/核心保持；全部通过项均原checker通过且unknown0。初始cwd改为真实可执行父目录，盘加入同ref原text.txt与mnt夹具；输入变化如实记录，不冒称与旧盘相同。具体机制/限制/二进制与镜像SHA见[文件设计](design/files.md)。

| 状态 | 数量 | 项目 |
| --- | --- | --- |
| 原checker通过且无未支持调用 | 17 | brk、clone、dup2、dup、exit、fork、getcwd、getpid、gettimeofday、open、read、sleep、uname、wait、waitpid、write、yield |
| 用户异常 | 1 | mmap（未实现222返回值被当作地址，cause13，内核继续） |
| 失败 | 14 | chdir、close、execve、fstat、getdents、getppid、mkdir_、mount、munmap、openat、pipe、times、umount、unlink |

close/openat/unlink等即使unknown0，仍因create/写未支持等实际行为失败；**unknown0不是ABI完整或通过的充分条件**。所有32项和辅助test_echo共33条frame/heap/live记录再次独立复核相等；task1为保留失败、fetch0。原open/read串口真实输出text.txt两行，不只看exit0。LA仍0/32，LTP和平台未验。日志在`logs/remote/run.2cd01048/logs/basic-baseline.bJMN97tI/`及同run的commander-audit.json。

下列12/32等为前一阶段历史证据。

## 进程阶段新矩阵（2026-11-19）

`run.fa05b436`，dirty源归档 `49e1a8a5df7e363ebeb20f0c2e3befa753fb84f41ad8ca50b72b66b881f50052`：同一默认无initrd磁盘启动实际执行全部32项和test_echo辅助ELF，固定源/ref/构建适配和原checker不变。**12通过、19失败、1用户fault；0超时、0未运行。** 进程改动及错误/双架构边界见 [进程族](design/process.md)。

| 状态 | 数量 | 项目 |
| --- | --- | --- |
| 原checker通过且无未支持调用 | 12 | brk、clone、exit、fork、getpid、gettimeofday、sleep、uname、wait、waitpid、write、yield |
| 用户异常 | 1 | mmap（仍对未实现返回值当地址使用，真实cause13） |
| 失败 | 19 | chdir、close、dup2、dup、execve、fstat、getcwd、getdents、getppid、mkdir_、mount、munmap、openat、open、pipe、read、times、umount、unlink |

exit现有真实fork/wait和零unknown审计，不再只是早期弱oracle偶然通过；旧否定证据仍保留。getppid现在执行真实机制而非ENOSYS，但这个独立装载根的parent=None/0仍不满足上游正父PID断言；子进程getppid另在directed probe实证，不能捏造根父进程或将该项记通过。

Codex直接逐项读summary/checker/串口，并用独立PowerShell断言复核32项、12通过全为unknown0且原checker通过、33条（含辅助）frame/heap/live资源记录全部平衡。相同contest kernel-rv SHA `3373988ffee58be8f87e307f92321dc8fdb509d149e4c06c88624785f34f78de` 与强化process-check产物一致；盘SHA `961359650a1f015eeec0dd88c1ce3aa5a2ea212db06f6893367268eebf2a0f01` 前后不变。不同归档不冒称相同源码快照。忽略证据在 `logs/remote/run.fa05b436/logs/basic-baseline.QuKZhKgP/` 和 `commander-audit.json`；task1为仍有真实失败、fetch0，CLI不是全过。LA0/32、LTP/平台仍未运行。

以下保留进程实现前的首轮历史矩阵。

2026-11-19后续：普通文件稀疏读取已修，最终run.mn9sHEkL/c1fcea16…中32项及test_echo均实际执行，无未运行项；clone现在因进程调用未实现而失败。当前6支持通过、24失败、1fault、1原checker过但unsupported，原checker全过仍7；详见design/ext4-ro.md的稀疏阶段。下面保留修复前的首轮矩阵。

2026-11-19，run.WbftVwk3/dirty归档511dae58…，完整SHA与环境见design/boot-plan.md。默认make all，一份32MiB自制clean ext4盘，固定ref8b58dd16…的32个源程序加test_echo辅助ELF，显式静态/非PIE/无build-id构建适配；不是平台预编译盘，不是比赛成绩。来源/源码/命令/ELF和盘SHA/原始失败全部留存，原checker未修改。

收集器按每个内核执行边界分离串口，防止失败项缺END时吞入后续程序输出；保留内核结果、原checker原计数/退出状态、资源恢复及未支持调用。未被发现/未装载项写not_run，不能因收集失败就省略该项。summary含32项及单列辅助程序，附收集器/清单/适配器SHA。失败使任务返回1，不能把“收集完成”描述为全部通过。

| 状态 | 数量 | 项目 |
| --- | --- | --- |
| 原checker通过且无未支持调用 | 6 | brk、getpid、gettimeofday、sleep、uname、write |
| 原checker通过但机制未实现 | 1 | exit（clone220、wait4 260均ENOSYS） |
| 用户异常 | 1 | mmap：把未实现调用返回-38当指针，实际用户load page fault；内核恢复并继续 |
| 未运行 | 1 | clone ELF的稀疏区间被当前受限ext4拒绝 |
| 失败 | 23 | chdir、close、dup2、dup、execve、fork、fstat、getcwd、getdents、getppid、mkdir_、mount、munmap、openat、open、pipe、read、times、umount、unlink、wait、waitpid、yield |

**不能把7个原checker全通过写成7项机制已完成。** exit源只断言fork返回不为-1，随后比较wait返回与子PID；两项真实返回同样的-ENOSYS时误走exit OK分支，原checker只看该输出即可2/2。内核不把返回改成假成功或为测例特判，独立unsupported调用审计揭示此限制；exit原判定照实保留。

审计只记录每次用户执行未实现调用的饱和计数及首/末号码，不是完整调用历史。SYS调用返回语义不受计数影响；单hart非抢占S态串行更新，装载器在进入U前重置、返回后打印，避免诊断污染用户START/END载荷。主修复循环也保存审计：即使原checker全过，存在未知调用仍不能记支持通过。

当前失败集中于真实进程创建/等待、FD/路径/文件系统、内存映射；不能逐个写常量返回取分。先修真实稀疏文件读取，使clone能实际进入U，再按共同机制推进fork/wait与文件接口、回归关联集合。

## 适配器修正与负面证据

- mkdir_是可执行名，但实际函数/marker为test_mkdir、模块mkdir_test.py；清单显式aliases，不改C或checker源码。
- execve成功后test_echo打印END main，而不是END test_execve；清单按原源记录end_markers，单项切片避免独立辅助程序的END main被借作父程序成功证据。新增契约测试验证该协议差异和审计缺失拒绝通过。
- 首轮run.pwfYKUas/48d31584…因收集器误假设所有用例都有执行记录而assert，退出1且保留原始日志；修正后对原日志重新分析（适配器SHA单列），随后在上述最终同归档重新实跑，未覆盖失败证据。
- clone对应inode16、size56144。原日志明确“a hole in the file is not supported”；本机WSL debugfs1.46.5只读stat看到logical0-1和3-13，即第2块为合法洞。这是文件读取支持缺口，不是ELF没构建或应修改测例。未清零未知错误、未改盘让它看起来连续；后续实现应保持坏extent/I/O与合法洞的区分。

18项Python契约通过，但并不替代上述真实执行。尚无完整smoke/LTP、LA官方执行或平台得分。复现 `bash scripts/remote.sh basic-baseline`；它会跑完整32项以更新里程碑，日常修复仍用regression机制组/失败集合，不反复跑全套。

代码、验证和文档均由Codex直接完成；AI贡献如实记入ai-usage.md，无暂存或提交。
