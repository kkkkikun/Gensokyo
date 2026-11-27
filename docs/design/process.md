# RV 独立地址空间的进程族

2026-11-26，`wait4` 接受 `WUNTRACED`、`WCONTINUED` 与 `WNOHANG` 的组合，双架构共用参数解码。当前进程模型只产生退出事件。该接口保持匹配 PID/进程组、真实终止状态、回收和 rusage 规则。LoongArch 原盘 shell 的反复 EINVAL 由此解除。[原盘阶段](../stages/2026-11-26-busybox-lua.md)

2026-11-26，`clone3` 的私有地址空间 SIGCHLD 子集复用现有 fork 事件与 TID 检查。版本化结构先经过有界拷贝，合法但超出能力的请求保留 ENOSYS，供 libc 回退。[机制与限制](../stages/2026-11-26-clone3.md)

PID stat 的调度状态与身份快照见[进程视图](proc-pid-stat.md)。

[时钟休眠](clock-sleep.md)通过保存的用户上下文和稳定计数器截止挂起单个任务，和 wait/pipe 使用同一个协作式调度器。

后续 wait4 的非空 rusage 支持见[资源统计设计](wait4-rusage.md)。下文早期限制与证据按当时快照解释。


2026-11-24新增[CPU记账](cpu-accounting.md)：Task原始tick账本，fork子零/exec留/zombie存/wait消费一次转移（含copyout EFAULT），阻塞与其他任务执行不计入该任务。Rust U/S切换边界采样精度有限，不意味着线程组或完整vtime支持。


2026-11-23后续增量：[execve事务](exec.md)保留原Task与独立FD表/共享描述引用，成功关闭CLOEXEC、重置捕获信号/thread及新上下文，失败保留旧程序；PID/组/会话/NOFILE延续，父对已exec子setpgid返回EACCES。下文早期未实现边界是历史阶段记录，不替代最新设计。


2026-11-23扩展：旧文的无监督者/根和孤儿parent0/无进程组/只支持正pid或-1是历史边界。当前新增[进程组设计](job-control.md)：kernel run/reap continuation拥有真实身份与初始会话，初始用户根及孤儿由它监督；支持组wait和真实sig0/SIGKILL。64用户容量保留，kernel身份单列。既有MAP_SHARED见shared-vm.md，不能再把所有用户页描述成永远private。


2026-11-20复审修正：旧process-loop在fork后子先运行并立即spin，故run.c85d58a8的超时只证明“含子任务的族可超时”，**不能证明父已经退出/孤儿超时**，前文对此的解释过强。探针现先yield让父真实退出，再由子验证getppid=0并打印PROCESS-ORPHAN-VERIFIED，随后无ecall自旋；run.b271479c的完整process-check已接受该加强断言，原失败/旧证据不删除。后续FD将write等也变为拥有型File事件；resume探针仍逐项验证64槽，但恢复次数变为2次yield+4次write=6，不以旧计数2误判。当前FD设计/实测边界见files.md（新阶段）。

2026-11-19。前置整数现场恢复已接入真实父子进程：通用 raw clone(SIGCHLD)、exit、wait4 和 cooperative yield。内核不识别测例名、输出或期望 PID。实现入口为 `kernel/src/process.rs`、`mm/user.rs`、`syscall.rs`、`user.rs` 和 RV trap；早期仅身份分配的边界见 task.md，前置汇编约定见 user-context.md。

## 选择与当前边界

采用 eager copy 和有界进程族：Task 一起拥有 PID、Space、整数 Context 和 Ready/Waiting/Zombie 状态，Vec 预留 64 槽，不在 trap 中分配/切换。与 COW 相比，它多复制用户页，但无需在当前阶段同时引入页引用计数、写故障拆分和共享页回收；每个 frame 的唯一所有权可沿既有 Drop 机制检查。它适合当前小静态 ELF 和 basic 进程路线，不声称比 COW 更快或全局最优。后续大地址空间/LTP 应测量复制成本再考虑 COW。

调度发生在 yield/fork/wait/exit/fault 事件边界，按槽循环选 Ready；保存对象不持原 trap 帧或内核栈引用。普通 syscall 在当前切片内完成，nanosleep 仍轮询，因而可阻塞其他任务；timer 仍是整个测例的终止预算，不是调度时间片。没有内核栈挂起、S 态抢占、线程/共享 VM、信号投递、进程组、init/subreaper、execve 或 FD 继承。本阶段不构造假父进程来让根程序的 getppid 返回正数：根和孤儿返回 0，真实子进程返回真实父 PID。

## 页表、生命周期与错误路径

- 用户页记录虚拟地址和 OwnedFrames。fork 仅在父空间冻结、SIE=0、单 hart 且已恢复 kernel root/清活动指针后执行；每个 image/stack/heap 页验证 4KiB、U、非 device、物理地址与所有权一致，再复制整页已初始化字节到新 frame。子 Space 自己拥有所有用户页和表页，内核数据仅从真正的 kernel tables 复制 U=0 映射，绝不从父空间继承用户 leaf。
- RX/RW/显式允许的 ELF RWE 权限保持；heap 保持 RW/NX、break 及实际映射页集合。用户窗口仍受既有范围检查，kernel W^X 不变。phys::copy_identity 是集中裸访问点，要求 RAM 范围、完整初始化、冻结源、互不重叠的独占目的；调用者在新代码执行前 fence.i。
- 页元数据 fallible reserve 发生在映射发布前；子 Space 完整复制后才分配/发布 PID 和槽。任意中途失败由所有权析构回滚，父字节/映射不变；数据/表页或元数据不足返回 ENOMEM，无空槽/身份资源返回 EAGAIN，未知父/不合法已有映射属于内核不变量错误而非假装资源不足。
- 每次 U 进入仅发布该槽的身份；borrow guard 限制活动 Space 只被 syscall 独占借用一次。handler 先释放借用，再复制 Context、sepc+4，正常退回 Rust。run_context 恢复 kernel root、失效 TLB、清活动指针后才允许进程族操作/丢页；共享可信 trap 栈上没有挂起帧。
- exit/fault 先释放该 Space 和 Context，但保留 Zombie 的 PID；直接子女此时就失去父关系，不等到 reap。wait 才释放被等候子 PID，孤儿 Zombie 自动回收，仍存活的孤儿继续可运行。父退出不允许子继续拿已释放/重用的父 PID 作亲缘依据。
- wait4 支持正 pid 或 -1、options=0/WNOHANG、空或有效 status；pid/options 按 Linux int 宽度截取，INT_MIN 返回 ESRCH。无 eligible child 返回 ECHILD，活子+WNOHANG 返回 0 且不碰 status，阻塞等待保留续点。退出状态低 8 位移到 wait status 高字节；用户故障用相应终止信号编号编码，不代表完整信号实现。
- **状态写回失败也消费 Zombie**：先 reap，再向父用户内存写 4 字节，失败返回 EFAULT，下一次 wait 得 ECHILD。此顺序以 Linux v6.12 kernel_wait4/do_wait 核对，纠正了本阶段最初“错误指针保留僵尸供重试”的错误设想。rusage 非空明确 ENOSYS 并审计，进程组选项/其他 wait 标志及 clone 非 SIGCHLD 模式明确拒绝，不能据本子集宣称 Linux 完整兼容。

预算守卫跨整个进程族保持原绝对截止，fork/恢复/父退出均不 rearm。S 态清理时 SIE=0、kernel root 已安装、活动指针已清；timer 不持任何 Space 引用，因此每个子空间可在守卫仍存活时释放。族结束/预算到期先回收所有槽和身份，再撤销 timer，下一独立 ELF 不继承 pending 状态。它有别于旧单程序阶段的“取消后才丢唯一 Space”顺序；安全依据是清理阶段不能被 STIE 抢占且不存在活动 U 空间。不能推出可抢占任意 S 态死循环。

## 双架构与验证边界

VM/PID 的共有算法保持双架构构建；进程族、整数切换和 syscall 运行链当前仅 RV。LA 仍没有用户态/ELF/PCI 磁盘执行，不把宿主算法或 LA 编译算作官方通过，已知 LA NX XFAIL 不改变。

首轮服务器 `run.86e3ec63`，dirty 源归档 SHA256 `5948a7da5efd5586b475f8f971a81c261771e62c1e8b1ac91cfe0f3090cbc75e`，基线 HEAD 7b6965e 不代表被测提交。固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，nightly-2025-05-20、QEMU10.0.2、8CPU/16GiB、smp1、非特权无网络容器，native 运输不变。

执行 `make check`、contest RV Clippy -D warnings、`bash scripts/process-probe.sh`、`python3 scripts/regression.py clone exit fork wait waitpid yield`、core 六例、`bash scripts/probe-user.sh`、`make all`，task/fetch/overall 均 0。212 宿主测试和双默认 Clippy 通过；六进程例原 checker 各为 clone4/4、exit2/2、fork3/3、wait4/4、waitpid4/4、yield4/4，无 unknown 调用。原核心六项保持。initrd 开发适配与默认无 initrd 磁盘探针分开记，不冒称平台原盘。

首轮自写 process 探针真实创建 68 子/后代，reaped69（含根），父子内容/物理隔离、实际 getppid、子 heap shrink 不改父、WNOHANG、EFAULT 消费、63 Zombie 上限/EAGAIN/重新分配及孤儿继续均通过；frames260968→260968/live0/HeapStats 相等，正常关机。内核 user-probe 另验证 RX/RW/heap 物理页与权限、RX 拒写、子 shrink、controlled data-frame budget1/2 部分复制失败回滚；这是配额注入，不是整机真实 RAM OOM。原 user 三轮12场景、nested 栈不相交保持。

完整串口、逐项 checker、summary、镜像/ELF SHA 在忽略目录 `logs/remote/run.86e3ec63/`。

强化最终 `run.c85d58a8`，dirty 归档 `2026a93f91b4e246c2a9403c9c0b4be0f8ff20b1f4d256d5beaebe2f47f8a0af`：完整 process-check（在首轮链中再加入 resume-probe）task/fetch/overall0，212宿主、Clippy、原进程6+core6、user/nested、默认双构建保持。`logs/process-probe.OUF0ymnT/` 同一次启动先运行 root退出/孤儿无ecall自旋程序，在原deadline51347445、observed51406980真正timer超时，children1/reaped2；再运行强化process_probe，实际69子/后代、reaped70，子page fault返回wait status11，父未损坏并完成。两项frames260968→260968/live0/HeapStats逐项相等，原盘摘要不变。探针不是官方新增通过数。

同 run 的 `logs/resume-probe.u0KvAmdC/` 继续验证反复yield不延预算、随后两轮64整数槽/SP0/PC恢复及纯用户载荷；不能只用fork输出代替汇编恢复回归。contest kernel-rv SHA `3373988ffee58be8f87e307f92321dc8fdb509d149e4c06c88624785f34f78de`，process镜像SHA `7a4f68abb084369a39818a2c9f0afbaa96063bea18811006e5404d529ab9a9c7`，两个probe ELF/反汇编和完整日志随run保留。中间失败run.f8fe198d因探针误选已映射栈页，task1，见debug-log；未把它写成内核故障已修。32项同机里程碑与过滤离线交付另列快照。LTP、LA用户态、真实平台预编译资产和平台得分均未验证；未提交。

同机完整 basic：run.fa05b436/dirty `49e1a8a5df7e363ebeb20f0c2e3befa753fb84f41ad8ca50b72b66b881f50052`，32项全部执行，12通过/19失败/1fault，33份资源记录（含辅助）全部平衡；与强化探针contest RV二进制SHA相同。任务因未实现项退出1，fetch0，失败保留，详见../basic-baseline.md。

交付回归：run.020e5149/dirty `f7b47025f4f74f755c3711bac910a5d2e27c5000d6350f055c6c3ab41ac8a5cf`，18 Python契约及过滤所有隐藏路径的861文件源树，空target离线disk-suite/default contest双ELF均通过，机器号243/258及ET_EXEC核对，task/fetch/overall0。不是LTP/LA用户态或平台资产验证。最后新增/修订过程文档不改变上述被测kernel；工作区仍dirty，不代表已提交候选。

Codex 直接实现、架构审查、服务器验证和文档定稿；前置框架涉及 MiniMax。用户独立掌握程度未验证。提交草案（仅说明，无暂存/commit）：

```text
feat(task): fork isolated user spaces and reap real child processes

Own integer contexts and address spaces in a bounded cooperative family.
Copy initialized user pages transactionally, preserve parent/child returns,
retain zombie PIDs until wait, and reclaim orphans on the kernel root.
Match wait4 status-copy error consumption and preserve the family deadline.

Validation: 212 host tests, dual default/RV contest Clippy and builds;
six upstream process cases plus core six, private memory/heap, wait errors,
zombie capacity/reuse, child faults, orphan and partial-copy rollback probes,
whole-family timeout/recovery, 64-slot/SP0 resume and user/nested regression.
Configured-disk basic: 12 pass, 19 fail, 1 fault, all 32 run; 33 balanced
resource records including the auxiliary program. Hidden-filtered fresh
offline dual-ELF builds and 18 Python contracts pass.
Only RV separate-address-space SIGCHLD/limited wait4; no preemptive scheduler,
exec/FD/LTP/LA user/platform claim. Codex implemented, tested and documented;
earlier framework involved MiniMax. Additional acceptance evidence in docs.
```
