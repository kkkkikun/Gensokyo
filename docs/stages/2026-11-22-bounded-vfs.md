# 有界 RAMFS / VFS 阶段记录

所有以下运行均为基于 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的未提交源码快照，不把该 commit 当成被测完整代码。固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，服务器容器 8CPU/16GiB、非特权/离线，pinned nightly-2025-05-20、QEMU 10.0.2，guest smp=1。日志均忽略，不入 Git。

| 快照 / 归档 SHA256 | 实际命令与结果 |
| --- | --- |
| run.dcda8921 / e9b644a6190601e265b97e02f73a09057b0da4608a2dd4058c9547808e70ed51 | ramfs-check：默认241/组件243宿主、双 Clippy、双真实原组件/有界后端/堆失败探针、默认双构建通过；task/fetch=0。此时没有统一挂载层。 |
| run.060bcd7b / 6e0081bd422dec86a52c84c9fe1afcea08ce3f9dfc1d8aa530459ea8ed03cbe4 | vfs-check：默认244/组件246宿主、RV contest Clippy、双组件探针、FD/metadata/VM/ELF-chain 回归通过；原静态源夹具 basic 19通过/12失败/1fault，计分器19。task=1正是保留的非全过 baseline，fetch=0；不是这次新增失败，也不是原始平台盘或平台分数。 |
| run.e792f389 / 7c5124ccc22ddc9e541aa248675cbd1dc8d3956f98c7621a1542f9ef0a2f45a3 | ramfs-check：默认246/组件248宿主、双 Clippy、双真实 VFS/原组件/有界探针及默认双构建通过；task/fetch=0。包括外层路径规范化和挂载根父 inode 修正，但不包括随后增加的虚拟挂载重复创建/祖先删除保护及非空旧数据 OOM 核验。 |
| run.fa5dd20b / b8b84966c427d5b999aff622dd3c51dcb7dfc5cb873e420ec5d066c551206fa2 | 最终代码 ramfs-check：默认246/组件248宿主、双 Clippy、双实际组件/有界后端/VFS挂载/完整堆回收、默认双构建全部通过；task/fetch=0。包含虚拟挂载保护和非空原字节 OOM 回滚核验。之后仅改文档/模块说明，没有重跑无关内核回归。 |

完整执行命令保存在每次 `logs/remote/<run>/run.txt`，构建/宿主检查为 task.log，真实串口为其 logs/ramfs-probe.* 子目录，相关机制各有独立日志目录。ramfs-check 的固定命令见 scripts/remote-native.ps1 / remote.sh；没有完整 LTP 或额外官网提交。

源审发现并修正的具体问题：虚拟 `/tmp/../created` 下发给不认识 `/tmp` 的 lower 失败，改为父组件逐项解析后规范化；挂载根 `..` 错指 RAM 根，改为外层父 inode；目录别名按路径字符串比较会漏挂载项，改为目录身份；虚拟挂载点不应允许 lower 创建隐藏同名对象，其祖先也不能被当空目录删除。新增针对性反例，不仅依赖通过数量。原组件初次 stats cfg 编译失败继续保留在移植基线记录。

设计/限制见 [有界后端](../design/bounded-ramfs.md)，来源包/许可和原组件验证见 [移植基线](../design/ported-ramfs.md)。Codex完成适配、审查、探针、服务器验证和文档；上游贡献保留，不写成开发者独立原创/已掌握。本阶段没有新的 Git 授权，未暂存/commit/push。

提交草案（需最终审阅具体 diff 与授权后才可执行）：

```text
feat(fs): add bounded RAM nodes and an explicit VFS mount boundary

Adapt the attributed RAM file-byte behavior with fallible allocation,
checked offsets, capacity/node quotas and owned open-unlink lifetimes.
Use typed disk/memory nodes, stable metadata and a checked directory mount;
preserve lower read-only semantics and shared FD offsets.

Validation: dirty snapshot run.fa5dd20b passed 246 default/248 component host
tests, dual Clippy, dual real heap/OOM/mount probes and default dual builds.
FD/metadata/VM/ELF-chain and basic regression ran at run.060bcd7b before the
directed mount fixes. Existing basic remains 19/12/1; no writable
user syscall, LTP pass, LA user execution or platform score is claimed.
Codex implemented, reviewed, tested and documented this adaptation; pristine
upstream source and its Apache-2.0 attribution remain preserved.
```
