# 增量命名空间与真实 basic 24/32

2026-11-22。默认 `contest` 已启用跨程序/测试组持有的有界 RAM 新文件与目录。原盘文件仍只读，磁盘不变；不是完整OverlayFS/可写ext4。架构、身份/生命周期、别名与错误边界见 [设计](../design/root-namespace.md)。

结果：静态适配源夹具 **24通过、7失败、1用户fault**；固定 pre-20250615 原始发布盘的 musl/glibc 两组也各 **24通过、7失败、1用户fault**，均经过对应版本未经修改的原 checker。新增通过 chdir、close、mkdir_、openat、unlink；通过项实际 exit0、unknown0。不是官网成绩，没有本轮官网提交。

## 快照与环境

下列是基于 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的 **dirty未提交**归档，不能用基准commit冒充完整被测代码。镜像固定 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB/非特权/离线，nightly-2025-05-20、QEMU10.0.2，guest1GiB/smp1。

| 快照 | 归档 SHA256 | 实际结果 |
| --- | --- | --- |
| run.eab7ba6c | 64598a4b0373a777be0f495f05c0ab9f8fa65aa0f43ab8fe55c5fea8a01befc9 | 初始overlay库249宿主、默认双Clippy通过；未接boot持有。task/fetch0。 |
| run.0601cd6d | 8a4689580f4d653919348fc009fcb94e1fe9c310eb878d898aa32e5efa5faa8c | persistent-check：23 Linux运行器契约、249宿主、默认与显式feature双Clippy、真实跨程序/跨组probe、默认双构建通过；task/fetch0。 |
| run.f605d4b7 | b59d312a1249828958f5d45cfce850b42a7c41e55d2f07e0ba7d541875396ee9 | 显式feature源basic首次24/7/1；task1是保留未通过项，fetch0。 |
| run.80f2c4da | 0ab2a43718a01f36a4a03b014435496814ea2304d142f19e9001ea22556b8ce2 | 启用默认后root-accept：23契约/249宿主、默认双Clippy、真实持久probe、FD/metadata/VM回归与默认双构建全部通过；task/fetch0。 |
| run.1abfef03 | f51b01774c547ad58f9f52a6bc5df62bac239bfc4a4f055b5e3d0d5b4aaddab7 | 默认原始发布盘66次真实程序执行，58 exit0/6非零退出/2fault，零超时/零拒绝，完整双组/启动/关机、integrity_problems=[]；task/fetch0。匹配原checker判定每组24/7/1，判定器因真实未通过项返回1，不改原观测。 |

每次完整命令与源码状态在 `logs/remote/<run>/run.txt`，门与编译日志 task.log。root-accept固定命令见 scripts/root-accept.sh，不全跑LTP。原始盘任务从已有相同SHA资产复用压缩输入，不改来源或重下载其他版本。

## 真实执行与资源

跨程序证据：`run.80f2c4da/logs/persistent-probe.CaMmhlyD/serial.log`。musl creator把真实fstat得到的dev/inode和实际字节写入文件，退出时特意留打开FD；随后glibc verifier打开并比较同一身份与内容，unlink后仍从旧FD读到原内容，最后留下另一RAM文件到namespace Drop。程序间heap确实不相等，验证脚本要求这一点，不能用一次启动或两个exit0冒充持有性。两个程序frames不变、live0；最后完整HeapStats相等。

原始盘证据：`run.1abfef03/logs/platform-probe.vZke8ahJ/`。压缩盘 SHA `2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087`，解压4GiB盘 SHA 前后均 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`；发布资产id264113517、tag对应源 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`。RV产物 SHA `c1c3fec09f6709c110d59cb8d1b69ff8ea0159ffa54424c0ce5426c2bdbe8498`，与root-accept最终RV产物独立比较完全相同；LA构建产物 SHA `835068105dbb939699b7b06b86bc1e6808c2418d7345912a0c9a3708093135d7`，本阶段未实际运行LA用户测例。

匹配判定在 `adjudication-60a4c48d/summary.json`，由 scripts/adjudicate-platform-basic.py 读取既有观测、核对源commit并执行原checker生成，不重启QEMU、不改旧日志。保留原观测的58个exit0与checker接受48项（24×2）的差异；另有2个辅助ELF不计入32项。每个程序页和任务单独验收，heap_scope=namespace；最终 retained nodes15/file-capacity84/shadows4，然后Drop owner，HeapStats完整回到 capacity2097152/free2096496/allocations1/largest_free2096496。这里84是文件容量配额，不是整个FS堆字节归因。

## 仍未通过与下一步

每组失败：execve、getppid、mount、munmap、pipe、times、umount；mmap用户fault。map相关原始输入现在明确 `file len: 27`，已解决原来的0字节文件创建/写入阻塞。根据当前源码拒绝MAP_SHARED的分支和用户fault地址为-95，可定位到后续共享映射缺口；不是宣称已经实测正确MAP_SHARED，也不改成私有映射假成功。父进程身份、exec、pipe、时间和真实mount都保持缺口。

下一阶段按真实公共机制推进exec/pipe与早期少量原始LTP，并继续LA用户/PCI链；MAP_SHARED需要独立拥有/共享frame与写回设计，不用当前私有页简单冒充。默认RAM原文件写/删除仍EROFS，权限/时间/目录cookie/失联cwd有限语义见设计。known LA NX XFAIL继续保留。原始盘结果不替代本届平台有效分数，未执行LTP、LA用户或官网提交如实标注。

本阶段由Codex实现、审查实际diff/路径/所有权/错误与回收、写用户探针和日志判定、整理文档及提交草案；原RAMFS来源与Apache选项不变，没有新的第三方整体复制。未获得本阶段具体Git授权，未暂存/commit/push。

内核/原盘门结束后仅继续修订文档，并给用户导出日志分析器补相同namespace-scope兼容：完整audit才接受递延heap，截断audit如实记录错误而不丢弃原始尝试。WSL `python3 -m unittest discover -s tests/regression -v` 24项通过（原服务器23项加一个导出日志反例）；没有把这次脚本检查写成服务器新内核运行，也没有重复无关的QEMU回归。

```text
feat(fs): retain additive RAM entries across contest programs

Keep a boot-owned bounded namespace over the unchanged read-only lower tree.
Preserve lower directory identities and merge added children by device/inode,
including aliases, while retaining real RAM open-unlink lifetimes.
Audit pages/tasks per family and the full heap at namespace destruction;
report deferred heap scope explicitly rather than claiming per-family release.

Validation: dirty run.80f2c4da passed 23 harness contracts, 249 host tests,
dual Clippy/builds and real cross-group persistence plus FD/metadata/VM probes.
run.1abfef03 executed the unchanged release image: matching checkers accepted
24/32 in both RV groups, with 7 failures/1 fault retained in each.
No disk mutation, full OverlayFS, MAP_SHARED, LA user execution, LTP result
or platform score is claimed. Codex implemented, reviewed and documented;
the existing RAMFS source/license attribution remains preserved.
```
