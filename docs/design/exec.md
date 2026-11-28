# 有界 execve 事务设计（2026-11-23）

## 2026-11-28 `/proc/self/exe` 与 `/proc/<pid>/exe` 执行解析

`exec::is_proc_self_exe` 统一判定规范化路径是否为调用方自身的 `/proc/self/exe` 或 `/proc/<tgid>/exe`（与 `readlinkat(78)` 共用）。`process::resolve_exec_image` 在打开主映像与解析 `#!` 解释器时，将其解析为调用方当前 `process.exec_path`；`AT_EXECFN` 保留调用者原始路径，`process.exec_path` 与 `ProcComm` 更新为真实目标路径与基名，非自身 PID 仍由 VFS 返回 `-ENOENT`。该机制使 BusyBox `ash` 在无 `#!` 脚本收到 `-ENOEXEC` 后通过 `execve("/proc/self/exe", ...)` 重新调用自身得以正常工作。[Phase 3t 阶段记录](../stages/2026-11-28-phase3t-proc-self-exe-execve.md)

## 2026-11-26 流式主 ELF 与 shebang

磁盘主 ELF 现与动态解释器共用 4 KiB 映射暂存页。`process::resolve_exec_image` 在旧地址空间停止运行期间，从已通过普通文件和执行权限检查的同一个 VFS 节点读取最多 256 字节。`#!` 解析器接受以换行或文件结尾终止的首行，解释器路径后保留一个可含空格的参数。解释器也使用调用方 cwd 和相同权限校验，最多重定向四次。

`Input::redirect_script` 丢弃原 `argv[0]`，依次放入解释器、可选参数、当前脚本的原始拼写与原参数尾部，保留环境和最初 `AT_EXECFN`。每次重写校验与环境合计的 128 项和 16 KiB 限制。不存在的解释器、无效首行或超深链在候选映像提交前返回错误。启动命令选择 ELF，原盘 Lua 驱动在 BusyBox `sh` 中执行，驱动调用的有 shebang 的子脚本实走 `execve` 路径。[原盘阶段记录](../stages/2026-11-26-busybox-lua.md)

## 2026-11-23 初始 execve 事务

目标是替换现有单线程私有mm进程的映像，优先真实basic execve与通用机制。复用既有ELF/PT_INTERP映射器，不新增第二份ELF校验或先销毁旧mm再装载的不可恢复路径。

在Thread事件221后恢复kernel root并清除active borrow，再从旧空间复制path/argv/env为独有Vec。限制path含NUL4096、argv+env共128个条目/16KiB含NUL，拒绝EFAULT/E2BIG；NULL向量允许，空argv补一个空字符串。预算为项目边界，不声明Linux完整ARG_MAX。cwd按原Files解析；直接读VFS不占用户FD，因此NOFILE不会阻止exec。普通文件至少一个执行位；setid位明确拒绝95，不无声忽略。无脚本/execveat、多线程、凭据转换。

保留旧Task、mm、FD、信号、PID/组/会话/限额直到候选准备完成。主ELF与解释器字节映射后立即释放；候选空间有独有页表/帧和只共享的U=0内核半区。任意准备失败RAII释放候选，返回旧PC后的errno；无用户引用跨提交。

新栈64KiB、SP16字节对齐，包含实际argv/env字符串、NULL结束向量、主PHDR/ENTRY、解释器BASE、独立AT_EXECFN及新AT_RANDOM，参数跨页copy。boot保持原栈构造/读回检查，exec分支独立组装，需真实目标程序审查字段。

候选成功后的提交不再分配/返回错误：清理旧robust/thread注册，关闭CLOEXEC，重置捕获action但保留IGN/mask/pending，替换空间并drop旧mm，GPR/FP/fcsr清零、设置新PC/SP。Task本体与父子等待/NOFILE/cwd/umask/共享描述offset保留。TaskTable只在成功后mark_exec，使父对已exec子setpgid返回EACCES；fork新child不继承该标记。指令flush沿原映射器路径，未改汇编/Context布局。

峰值必须同时容纳旧mm、候选mm与单个ELF缓冲，可能ENOMEM；不能为了成功放宽堆常数。候选失败不保证随机流回退；消耗的boot随机流不可重放。文件不持执行期写锁，暂不声明ETXTBSY、完整symlink/权限/setid/capabilities语义；解释器错误映射仍受原loader静态reason边界约束。LA只公共模块/构建回归，用户/PCI尚缺。

正反例与源码/产物/日志见[阶段记录](../stages/2026-11-23-exec.md)，最终验收按实际收口记录；未授权提交。

用户输出边界：prepare_image的boot诊断只在boot入口打印，exec阶段成功/失败均不输出装载日志。原checker严格比较START/END内用户行，不能用输出适配器过滤内核日志伪造通过；自有探针也设边界拒绝污染。段重叠验证在最多32个头上二重扫描，避免事务准备仅为验证再分配；ELF元数据OOM与格式拒绝显式区分。实际ENOMEM注入尚未执行，资源回滚实证目前来自反复lookup/格式/解释器失败与最终帧/堆守恒，不能写成每个分配点均经故障注入。

取舍：保留原Task而非另起Family/新PID，才能延续父wait、进程组和描述offset；复用原解析/映射器而非复制一份exec loader，避免两个入口在权限/页数/解释器约束上漂移。boot栈路径保留原readback，exec增加通用向量分支以控制本轮改动；以后若加入脚本/execveat/另一架构，应收敛为带类型的装载请求与错误，当前显式reason→errno适配不是长期完整Linux装载接口。上述选择适合现阶段单线程模型，不宣称对后续所有需求全局最优。

Input只在候选准备期间存活；PreparedImage只含拥有型Space和PC/SP等数值，不含path/argv/env或ELF缓冲借用。准备函数返回后Input和临时字节先释放，提交不依赖旧用户栈；Files原表在fork时已独立，close_exec只减少当前表引用，共享open description与其他进程表继续存活。Signal action表的fork深拷贝同样保证exec重置不改变父进程。
