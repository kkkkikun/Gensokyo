# 单次启动的串行磁盘程序入口

后续：suite现支持RunOptions单程序预算，见[watchdog](watchdog.md)；下文“无程序超时”为初版阶段边界。默认入口、正式盘和脚本支持仍未完成。

2026-11-19。此前六项官方程序每次各自启动QEMU、轮换/init镜像，不能证明同次启动的多程序资源生命周期。本阶段新增可选disk-suite，默认make all尚未改变；不把实验入口称为正式测试盘适配。

## 选择与边界

`boot_programs::discover`是纯no_std策略：从根目录按广度优先枚举，按四字节ELF魔数发现候选，不按测试名或期望输出选择。路径是原始字节，沿用ext4验证；跳过点项，不跟随软链接，目录inode只访问一次以限制循环/别名。上限64目录、4096条记录、深度4、128候选、路径4096字节；到达上限明确limited，不称完整覆盖。非ELF、拒绝数及首个实际错误分列。分配失败传播NoMemory，没有无界递归或新增unsafe。

广度优先避免单一深子树先耗完预算，但全盘ELF发现仍可能选中交互工具、辅助文件或动态库；它不是正式测试脚本语义，不能直接作为最终默认启动策略。要根据实际盘与脚本补通用执行计划/入口，不能硬编码成功用例白名单或把不支持的程序伪装通过。

`ReadOnlyVolume::read_dir`先核对卷身份再做任何I/O，重新读取inode并要求目录，返回拥有型名字；复用既有格式、分配和I/O错误契约。原私有entries_of只接收内部生成的本卷节点。公开接口的跨卷拒绝在设备读取计数上验证。

`disk_elf`拆成open_volume和run_path，原/init适配器仍用相同实现。单次打开并持有只读卷跨越整个序列，每个候选完整读入有界缓冲，再通过已有run_bytes生成新地址空间、栈和PID；argv0改为实际路径，仍受已有启动块长度限制。没有改页表、陷入汇编、用户拷贝或syscall语义。

每次返回时共同装载器已恢复内核root/失效TLB、清活动空间与当前身份、释放进程和拥有型页。随后才释放文件字节并执行下一项。卷的独占借用可跨U态，因为当前陷入不访问FS，也没有全局卷引用；未来FD/syscall集成不能直接把这个借用模型当作可重入全局FS。驱动的一次claim和到关机保留的队列/Box不变，不在程序之间重开设备。

序列比较每项前后的物理空闲页、live PID和完整HeapStats，变化就停止并报告，不继续依赖可能损坏的资源状态。验证拒绝和用户故障后仍可继续。Exited(0)只计真实退出，原checker才判断官方断言；两者不能混淆。

仍为单核、关中断、一个用户程序运行到结束。**尚无用户程序级抢占/超时**；永不陷入的程序会阻塞序列，只有宿主整个QEMU的超时。没有shell、脚本参数、cwd/FD/exec/fork/wait/动态加载、LA用户态或平台成绩。目录/extent支持与未校验CRC限制继承ext4-ro.md。

## 真实验证

固定比赛镜像、nightly-2025-05-20、8CPU/16GiB、smp1、非特权、离线。Codex直接实现和运行，无MiniMax新派发、无暂存/提交。

- run.rMBZALQE，dirty源码归档 `1feb49d04c10804b9f33e7a564ee6c41526beb0404ae900161cc05902c9e4583`：201宿主测试、默认双目标及disk-suite双目标Clippy、同机运行和无盘/坏盘控制、默认双ELF恢复；任务和证据取回状态均0。
- 自制4KiB clean ext4盘模拟/musl/basic布局，非完整官方盘。一次QEMU无-initrd，发现4目录/13项/8个ELF候选，跳过空文件和普通数据；先拒绝13字节坏ELF，再执行由官方write副本入口替换0x0000构成的故障探针，实际cause2/PC0x1000；随后write/getpid/uname/brk/gettimeofday/sleep原checker分别2/2、3/3、2/2、3/3、3/3、2/2。故障副本不是官方新结果，源测试未修改。
- 7次实际用户执行PID各不同；8次尝试帧260973→260973、live0，heap的free/allocations/largest_free逐次一致。getpid实际观察PID3，不能写成永远1。盘前后摘要相同，完整命令/输入摘要/串口/检查器记录在logs/remote/run.rMBZALQE/logs/disk-suite.fjsYZsfR/。
- run.mm7aUl65，dirty归档 `6fde99f8b94c0b7258ba94089176d48b04662b5be997f661774fcb417cb257ce`：initrd核心六项、原单程序/init磁盘write 2/2及其帧/身份/关机、disk-elf Clippy和默认双ELF恢复通过。另一个归档，不冒称与上条同SHA；没有修改运行中的冻结快照。
- 新增7项宿主检查涉及原始字节路径、坏组件/长度、公开目录类型/跨卷无I/O、魔数/嵌套路径、I/O拒绝、目录别名、128候选限额。它们不替代QEMU的真实执行。

首轮run.CaIKuMKU的程序/检查器与默认构建完成，但root容器创建的mktemp目录0700导致SSH取回rsync错误23。证据仍留服务器，未清理，也不当作完整验收。新建证据目录改0755；remote.sh现在即使取回失败仍写run.txt，分列Task status/Evidence fetch status，Overall Status任一非零都失败。没有修改私有配置或全局权限。

本阶段没有完整smoke/LTP或实际官方镜像验证，没有新增官方不同用例，仍RV6/32、LA0/32。后续先验证交付构建与真实启动选择，再推进进程/文件能力。

复现：`bash scripts/remote.sh disk-suite`；兼容定向入口 `bash scripts/remote.sh disk-compat`，均不强制完整smoke。

提交草案（未暂存/提交）：

```text
feat(boot): discover and run disk ELF programs sequentially

Expose volume-owned directory listing and bounded content-based discovery.
Share the disk loader across the original /init entry and same-boot runs.
Stop on resource-accounting changes and retain refusals/user faults.
Make evidence-fetch failures visible separately from remote task status.

Validation: 201 host tests, default/suite dual-target Clippy, six upstream
checkers in one boot after malformed ELF and illegal-instruction probes;
no/bad disk, initrd-six and original /init compatibility, default builds.
No LTP/full smoke/LA user run, official-image or default-entry acceptance.
No guest per-program timeout or shell. Codex implemented, tested and wrote
documentation; earlier kernel work was assisted by MiniMax.
```
