# 可写用户文件链阶段验收

本阶段新增 syscall 处理与显式 `contest,writable-tmp` 开发策略，默认 contest 仍只读。用户探针真实创建/读写文件，并与 fork 子进程共享同一挂载；不声称跨独立程序持久、root可写、写测试磁盘、官方新增得分或 LTP 通过。设计、资源与受限 cwd 行为见 [可写文件设计](../design/writable-files.md)。

使用固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB/离线/非特权、nightly-2025-05-20、QEMU10.0.2；用户探针 RV1GiB/smp1、只读 MMIO 测试盘、无网络。下列均基于 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的 **dirty 未提交**源码归档，commit 不是被测完整代码。

| 快照 | 源码归档 SHA256 | 结果 |
| --- | --- | --- |
| run.c3548b2a | fe205a98e6bd3c1b2699b6844e6b8bb55ab47419b2d18e0422387ae16249ba7a | writable-check：246宿主、默认及开发feature双Clippy、真实RV可写用户探针、FD/metadata/VM回归、默认双构建通过，task/fetch0。此时尚未修正失联dirfd/cwd重定向。 |
| run.bbd39def | 9f061fbaa7a79748558440d34dc7e291d70322226ad894576d2a441e30bec1fa | 同一完整定向门通过，含旧目录身份核验、删除后同名重建反例、成功O_TRUNC与零写；task/fetch0。 |
| run.22d79922 | 4433a4871cbca206adad8f0950a32ad035d38030f33272bdb3283d30e4b1e695 | 默认basic-baseline收口：33个程序（32用例及辅助ELF）实际执行，checker仍19通过/12失败/1用户fault；task1是已知非全过基线，fetch0，无新增退化。 |

完整命令见各 `logs/remote/<run>/run.txt`；fixed task `writable-check` 依次 make check、RV/LA `contest,writable-tmp` Clippy -D warnings、scripts/writable-probe.sh、fd-probe.sh、metadata-probe.sh、vm-probe.sh、make all。原始构建与执行输出 task.log，探针分别保存 inputs.sha256/disassembly、mkfs/debugfs命令和日志、serial.log。磁盘前后 SHA 一致，内核与真实用户 ELF 摘要不混用；日志不入 Git。

最终用户串口 `run.bbd39def/logs/writable-probe.TnAwizOU/serial.log`：两组WRITABLE断言与COMPLETE各出现一次；真实 `/musl/basic/writable_probe` exit0、unknown0；children=1/reaped=2；frames260946→260946、live0；HeapStats 前后均 capacity2097152/free2096368/allocations3/largest_free2095584。依实际字节和源断言核对，不仅依据exit0。

验证包括：创建/EXCL、相对dirfd、mode/umask、真实字节、EFAULT不改offset、writev成功前缀、超限iovec先拒绝、截断/增长清零、APPEND不受seek影响、访问模式与lower只读、非空rmdir、fork共享字节/offset及独立umask、open-unlink的nlink0与旧内容、同名新inode、FD耗尽先拒绝create/TRUNC、尺寸失败保留、成功TRUNC在旧FD可见、零写，以及删除cwd/dirfd后同名重建不误指向新节点。

源审修正：原只读frontend路径拼接在可写目录中不再足以代表句柄。新实现保留Node并核对dev/inode，失联返回ENOENT，不假装完整Linux detached-dentry支持。该修正先于阶段验收，首轮成功不代替新反例复验。

LA共同代码/默认内核构建与Clippy通过，LA用户态及PCI链未实现，没有LA用户probe或basic通过。原始平台盘、官网与LTP没有在本阶段重跑；默认基础源夹具run.22d79922保持19/12/1。文档与源注释由Codex撰写，第三方组件来源保持，无本阶段暂存/commit/push授权。

提交草案（待具体diff/验证审阅及逐次授权；不执行）：

```text
feat(fs): serve writable file operations through owned VFS nodes

Implement mkdirat/unlinkat/ftruncate/umask and bounded file write/writev,
with open access/create/exclusive/truncate/append handling. Preserve shared
FD offsets, open-unlink identities, fallible allocation and lower read-only
behavior. Reject stale cwd/dirfd path identities instead of retargeting them.
Keep the per-family /tmp mount behind an explicit development policy.

Validation: dirty snapshot run.bbd39def passed 246 host tests, dual default
and development Clippy, real RV writable/fork/error/reclamation probes,
FD/metadata/VM regressions and default dual builds.
Default source-basic run.22d79922 retained 19 passed/12 failed/1 fault.
No root overlay, cross-program persistence, LA user execution, LTP result
or additional platform score is claimed. Codex implemented, reviewed,
tested and documented this stage; upstream RAMFS attribution is retained.
```
