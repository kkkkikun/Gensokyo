# 进程身份（单任务阶段）

2026-11-19后续：当前 TaskTable 是身份保留表，包含未 reap 的 Zombie；进程执行退出时单独 orphan_children，wait/孤儿回收才释放 ID。每切片从表读取实际身份。真实 Space/Context/Ready/Waiting/Zombie 生命周期由新增 [进程族](process.md) 管理；下文保留早期身份阶段设计和审查过程，“无fork/wait”不再描述当前 RV 功能。

## 职责和当前边界

`kernel/src/task/mod.rs` 的 TaskTable 管一轮启动内的存活身份与父ID，`task/current.rs` 发布当前运行身份，`syscall.rs` 从实际身份返回 getpid。它尚不是调度器、fork/clone 或 wait 表；没有僵尸保留/等待状态，不能把退出时释放ID当作 Linux wait 回收语义已经实现。

PID 非零，范围1..=32768；固定64个存活槽，无创建/退出时的堆分配。分配从上次候选继续并回绕，跳过活跃ID，表满、未知父等返回错误。身份发布由 ELF 运行器在进入U态前完成，返回后先撤回，再释放表项；用户帧仍按既有root/TLB顺序回收。首次分到PID1是实际分配状态，不是getpid分支硬返回常数。

初始程序没有父用户任务，所以parent=None（外部表示0）。getppid仍未实现；官方getppid要求正父PID不是捏造父任务的理由。当前每个程序可用独立QEMU/initrd运行，尚未证明运行时多进程并存或完整父子语义。

## 父关系与发布约束

首版退出逻辑选择最小PID的非直接子女接管孤儿，既不能代表“最老”也可能让A→B→C链在A退出后成环，Codex审查拒绝该设计。修订方向是：没有真实指定init/reaper时，直接孤儿先失去父关系，不把任意存活者当Linux init；后续实现进程模型时单独加入明确的收养/退出/wait语义。修复后的父链需有无环回归，不能只检父ID仍存活。

current模块用原子量避免static mut引用，但两项原子并不自动构成并发一致快照。当前依赖单核、关闭中断、发布/运行/清除不交错，未来SMP或调度必须重新建立同步契约。发布的父ID副本也不能代替将来动态父关系表的读取规则。

## 实际证据

`run.DtiW4Fe4` 官方write/getpid与`run.LdiWlBAJ`完整smoke同dirty摘要`7250a42b77e300d453ec8f6a007f73049b205417e9a4c892e31201c3f2278daa`，基于7b6965e：原checker分别2/2、3/3，退出0，内核分配PID与程序输出一致，live计数归零；标准46/2和user/nested保持。67项宿主check在另一脚本快照run.jopFwSmg，不称三次同SHA。

这些日志由MiniMax执行、Codex直接阅读源码/元数据/任务日志确认。后续父关系缺口已修为无reaper时直接孤儿parent=None；新增A/B/C根退出、PID回绕及遍历父链无环回归。修订后的最终run.yJZ5GzQC与run.zbGRSf65同dirty摘要ba780e31…，76项宿主/官方三例/完整回归通过，Codex直接复审后接受这个有限身份阶段。没有提交或将AI工作表述为开发者独立掌握。LA仅能使用库内身份算法，尚无发布该身份的用户态runner/syscall执行证据。
