# 拥有型用户整数现场与让出/恢复

后续已接 [真实进程族](process.md)、[RISC-V 用户浮点现场](fp-context.md) 与 [动态链接与 POSIX 兼容](abi-compat.md)：`UserEvent` 增加 `Fork`（含 `stack`/`flags`/`parent_tid`/`child_tid`）、`Wait` 与 `Signal`（`SignalRequest` 派发 `rt_sigaction=134` / `rt_sigprocmask=135`）的拥有型续点，且 `UserEvent <= 608B` 编译期断言不变；`run_user` 自检包装与生产切片诊断分离；RV64 `UserContext` / `TrapFrame` 与 `user.S` / `trap.S` 已扩展至保存恢复 `f0`–`f31`、`fcsr` 与 `sstatus.FS`（U 态 `Initial`/`Clean`/`Dirty`，S 态保持 `FS=Off` 并在 S 态 trap 上通过 `.Lskip_fp_save` 零填充 `TrapFrame` FP 槽位以避免触发 `cause=2`），`TRAP_STACK_SIZE` 增至 `16384`；`loongarch64` 仍无用户态与 FPU 现场。下文是前置单 runnable 整数现场阶段记录，其未实现项不能覆盖后续实现或扩大当前 LA/FPU 支持。

2026-11-19。真实fork/wait需要在没有活动trap借用时操作进程和地址空间；直接在syscall的独占空间借用里复制/切换不合适。本阶段先提供必要的可恢复入口，不宣称已有父子进程或多任务调度。

## 机制与所有权

RV UserContext为repr(C)的32个usize寄存器槽和PC；从TrapFrame逐值复制，无TrapFrame/用户栈引用。CSR不在输入中，恢复重新安装固定UXL64/FS-off/SUM-off/SPP0策略，不能用保存对象注入S权限。只有整数/PC，没有FPU/vector/TLS初始化或信号状态支持。

终止结果UserEnd继续保持小值（exit/fault/预算超时）；切片结果UserEvent区分Stopped(UserEnd)与Yielded(UserContext)。只有后者持大值，明确允许inline且编译期限制<=320字节，避免trap内分配以及另设全局快照槽的取放生命周期。首版把暂停塞进UserEnd导致LoadOutcome跟着膨胀，Clippy拒绝后已拆开，不用Box在trap里兜底。

SYS_sched_yield 124经真实dispatch返回Yield事件；dispatch先释放活动地址空间独占借用，handler再写a0=0、sepc+4并复制现场，正常返回Rust后走已有汇编内核续点。它不是直接给用户常量成功继续执行。当前只有一个runnable程序，内核返回完整kernel root/失效TLB/清活动指针后，选择同一个拥有型现场继续；以后进程管理器可在同一边界选择其他Task。

初次进入仍清可见GPR。恢复入口先用共享macro保存本次Rust调用者的128字节内核callee-saved/gp/tp/sstatus续点，再从不可变、对齐、存活的Kernel UserContext读取用户PC/GPR。布局偏移由Rust offset_of给汇编；t6作基址直到最后，恢复用户SP后不再经SP寻址S态数据。每次U进入前重新安装可信sscratch栈顶，S态约定仍0。SP/PC是CPU用户输入，不作为S指针，允许SP0故障/恢复探针；内核半区必须覆盖上下文对象、续点和可信栈。

run_context集中两种入口的根切换与gp/tp逐切片断言，unsafe调用方保证单hart、非抢占S态、完整映射/空间存活且无其他空间引用参与活动切片。保存对象不可变且不引用空间，来自同一Space的关联由当前唯一调用方维持；未来Process应一起拥有Space/context/PID。共享私有trap栈可复用，是因为所有handler已正常返回且原帧已无引用，不是把仍活动的内核栈挂起。

程序PID、地址空间、argc/argv和syscall审计不因让出重建/重置。外层预算守卫跨全部切片持有原绝对截止，不能以反复yield续期。仅终止后撤销预算/身份并回收空间。暂停过渡不打印日志到用户START/END载荷中；恢复次数在程序结束后报告。还没有fork、wait、进程就绪队列、抢占调度或LA用户切换。

## 真实验证

WSL命令启动在本阶段失败（Wsl/Service/0x8007274c），使用同学校服务器的native SSH临时通道；镜像/工具链、8CPU16GiB/smp1、非特权/无网络容器不变，未重启WSL/恢复AgentHub。凭据临时租约及原任务恢复见../native-transport.md。

- run.e6ff1a98，dirty归档 `5507c42ebe7717201555165d8b4663f3661028d761be2f29c2f29bc22c955f2d`：211宿主、默认双目标Clippy与contest RV Clippy、预算让出循环/两轮GPR探针、原checker核心六例、用户3轮12场景/2定向、nested帧不相交及默认双构建，task/fetch/overall0。
- 最终强化探针run.4a09a18c，归档 `72946fc42a51bbe84c3bfd97ae5c335f9d7c5ace1047d55a102d3e539f236832`：第一条恢复指令存非零RA，能发现错误PC跳过；两轮分别装入0x100/0x200系列不同GPR值，SP0，按实际ELF符号核对t6基址0x1300/0x1400。用户把捕获64槽编码输出，全部逐项相等，a0按yield约定0、a7保留124、x0固定0，其余值恢复；不是只看启动或几个字段。
- 自写user payload边界内严格只有预定header和1024字符hex，没有内核过渡诊断；代码没有把probe名称或数据写进内核。该探针不是官方新用例。
- 持续yield循环经历214496次真实恢复后在原deadline51412915/observed51413126超时，只arm一次；可在syscall边界或IRQ到期，不错误要求必须某一路。随后另一个ELF完成两次恢复并退出0；两项均frames260970→260970/live0/HeapStats相等，原生通道和任务均0。
- 两轮验证虽archive不同，实际contest kernel-rv SHA256完全相同：`46e37fe4482c6fdc2b03f05760d90a85bd35256cdac14e76e2508d8e16f76fb2`。最终probe只加强汇编/载荷判定和传输；不把不同整个源码归档冒称同SHA。

首轮run.bb819898在大枚举扩散处Clippy失败101；拆分后run.9e532f5f的GNU as拒绝li里的header符号差，改字面长度并汇编期assert。run.d7d78e91实际预算到期与寄存器已满足，但checker错误要求一定IRQ路径而失败；修正为原deadline相等、observed>=deadline及单次arm后才接受。保留失败，不用重命名成功覆盖。

实际探针、符号、反汇编、ELF/镜像SHA、完整串口保留在logs/remote/run.4a09a18c/logs/resume-probe.wWSLtKVc/，原核心与用户/nested在run.e6ff1a98。未运行完整smoke、全32重测、LTP/LA用户态/平台；不同官方机制通过仍6，不能用自写快照证明fork已实现。unsafe安全论证和观察不等于已验证所有CSR、实板或SMP。

Codex直接实现/审查/服务器验证并定稿；早前用户态框架涉及MiniMax，不描述成开发者独立掌握。未暂存/提交。

```text
feat(riscv64): resume owned integer contexts after user yield

Separate terminal outcomes from allocation-free slice events. Copy user
registers/PC after releasing syscall borrows, restore kernel roots before
dispatch, and resume without repeating fresh-entry register initialization.
Preserve the absolute budget and keep transition logs outside user payloads.

Validation: 211 host tests, dual default/RV contest Clippy and builds;
64 integer slots with SP0, repeated-yield expiry and reclamation, payload
integrity, six upstream checkers and user/nested regression. No fork/wait,
full smoke/LTP/LA user/platform claim. Codex implemented/tested/wrote docs;
earlier framework involved MiniMax.
```
