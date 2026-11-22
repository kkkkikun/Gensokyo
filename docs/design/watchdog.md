# RISC-V 单程序执行预算

2026-11-19进程后续：预算现跨整个 [进程族](process.md) 维持同一截止。子 Space 可在守卫存活时、kernel root/SIE0/无活动指针条件下释放；timer 不持 Space 引用，族清理后、下一 ELF 前取消。下文“先取消才释放唯一空间”为原单程序顺序，不是当前进程族实现；仍无 S 态抢占或调度时间片。

2026-11-19。解决串行磁盘入口被不再ecall的用户死循环或超长轮询nanosleep卡住的问题；不把超时当退出成功，不引入调度器。

## 设计与安全契约

RunOptions把argv0和可选Timespec预算作为调用方策略，suite统一提供5秒；硬件层不识别测名、不决定时长。原initrd和/init提供None，仍由宿主单例超时保护。未来执行计划可指定预算；5秒不是LTP的普遍适当上限。

RV watchdog独占单hart SBI TIME/sie.STIE：arm要求SIE=0且sie源全关，拒绝抢占已有中断所有者/重入；由真实DTB时基计算checked绝对截止，拒绝溢出/0哨兵。TIME/FID0成功后才启用STIE，固件拒绝则不进入U。守卫非Send/Sync，不借用用户页。

S态SIE继续为0，保留分配器锁、用户空间独占借用和驱动轮询的不可重入前提；低特权U可被已启用的监督级timer打断。user.S只纠正相关旧注释，未改栈/CSR/寄存器指令。scause中断位1/code5经可信私有栈进入Rust，记录frame/Rust结构尺寸/栈范围/用户SP。到时记录TimedOut，Rust handler正常返回后汇编走既有续点；早到则重排原截止并恢复同一sepc，不按ecall加4。早到防御分支未实际触发。

不能从任意S态Rust调用中直接跳走。nanosleep轮询和write分块合作检查预算，先正常返回dispatch并释放独占借用，再由trap边界终止；不是Linux信号或面向用户的EINTR/rem实现。其他有限S态工作可延迟检测，**不保证任意内核死循环、卡死MMIO或未来阻塞调用的硬抢占**；宿主总超时仍保留。

守卫在ELF/栈设置后、身份发布前取得，存活至run_user恢复内核root/失效TLB/清活动指针。退出/故障/超时及身份分配失败均正常Drop：先mask STIE，TIME设u64::MAX清pending，再清截止、恢复原sie、释放所有权；然后才清当前身份和释放页。handler不借用或销毁活动空间。无主IRQ或取消失败明确关机，不能继续下一程序。

这是当前单任务非抢占S态的有限方案。开放S态抢占需另审IRQ锁、借用与调度栈，不能据此宣称调度sleep/抢占多任务/SMP/LA支持。

## 来源与真实证据

直接核对本地sbi-rt 0.0.3的src/time.rs（TIME EID0x54494d45/FID0、RV64参数、清pending/MAX时间）和riscv 0.14.0的register/sie.rs（STIE位5/CSR0x104），位于../ax-pci/vendor。仅依据接口写自有asm，无新增库或复制库实现；a0/a1返回，a6/a7选调用，声明内存副作用。在线规范工具连接失败，不称本轮已在线核验；下列实验确认SIE=0时U可接收timer。

固定原比赛镜像/nightly-2025-05-20、8CPU/16GiB、smp1、非特权离线，源码均dirty：

- run.V0wM0Zgz，归档 `ce46e0c9b0d07e3dd2fcb284ab72c5e94d25ef3da9a78275d42af81705531903`：201宿主、默认/suite双目标与suite+user-probe RV Clippy、两超时后六原checker、initrd六例、用户3轮12场景/2定向、nested帧不相交和默认双构建。尚不包含后加SP0异步探针。
- 最终run.VabeWYr6，归档 `71fd8531e958b05ae5b7114cf6642fa88efefde141ad41ce4dd4d0dd47cae9a5`：201项、默认/suite双Clippy；单次QEMU坏ELF、非法指令、普通死循环、SP0死循环、60秒nanosleep及官方六例，另无/坏盘与默认双产物；任务/取回/整体状态0。
- 两个无ecall死循环分别在deadline/observed 52768923/52850758与103052250/103089682被真实code5 IRQ终止。frame0x8022ef40/尺寸288完全位于可信栈0x8022d060..0x8022f060，第二次用户SP0。尺寸来自Rust。60秒睡眠在153268365/153269842到达预算，正常释放借用后在syscall边界终止，没有等待60秒或跳过Rust栈。
- 11个ELF尝试为1拒绝、1fault、3timeout、6exit0；10实际PID各不同、10次arm/disarm，SIE前0/sie恢复0。每项帧260971→260971/live0/HeapStats一致，六原checker全过，getpid实际PID6。探针为明确标识的write指令替换副本，源测试未改，不计新增官方项；反汇编/SHA/命令/盘不变证据在logs/remote/run.VabeWYr6/logs/disk-suite.pwOqCtT8/。
- run.efSLCsyY，归档 `48404e2168dc133ca6ee5fd6416f546b59f1ed2ac98c57d22d2b4d688c7498f1`：最终API的initrd六例、/init磁盘write 2/2和回收/关机、disk-elf Clippy、默认双构建。不同归档分列，不冒称同SHA。

未验证每个寄存器值、实板、硬实时上界、SBI失败/早到分支；未运行完整smoke/LTP/平台/LA用户态，旧LA NX XFAIL未改记通过。不同官方通过项仍RV6/32、LA0/32。

## AI与提交草案

Codex直接实现、审查IRQ/借用/根切换并运行服务器验证、定稿文档；此前用户态/装载器涉及MiniMax，不称开发者独立掌握。未暂存或提交。

```text
feat(riscv64): bound sequential user runs with SBI timer budgets

Separate caller policy from timer ownership. Terminate expired user runs
without preempting S-mode Rust; polling syscalls return before trap-boundary
unwind. Cancel timers before releasing process/address-space state.

Validation: 201 host tests, dual-target Clippy/builds; infinite loops with
normal/SP0 stacks, long sleep, reclamation, six upstream checkers, initrd
and /init compatibility, user/nested probes. No full smoke/LTP/LA user run
or arbitrary kernel-preemption guarantee. Codex implemented/tested/wrote
docs; interface sources credited above, earlier work involved MiniMax.
```
