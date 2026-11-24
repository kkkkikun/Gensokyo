# ArceOS RAMFS 的组件移植基线

> 提交范围说明：本单元仅登记离线组件、原始输入与许可证。本文含后续集成的回顾记录，这些进展由后续提交交付，不表示当前中间树已连接用户可写VFS。

目标：利用官方参考家族的独立组件加快可写VFS工作，保留已有ext4只读装载、FD共享偏移和私有VM所有权。首阶段只验证原组件的可复现源码闭包、双架构编译与实际内核操作；没有向用户syscall挂载，也没有增加basic/LTP通过数。

来源为 axfs_crates 的axfs_ramfs/axfs_vfs 0.1.2，发布源码commit `2841e2dd7ef131cc98d465863f7b3badeb72907e`。从static.crates.io下载原始crate包，逐文件生成完整Cargo目录校验清单，包摘要为下载归档SHA；源码未修改，不从旁边项目的修改版整体搬入。axerrno固定0.1.0（不是本地0.1.2兼容转发包），避免无关0.2/strum宏依赖；新增spin0.9.8、lock_api0.4.14、scopeguard1.2.0，旧11包版本/校验不变。精确元数据见ramfs-import-manifest.json。

前三包的声明提供GPL-3.0-or-later OR Apache-2.0 OR MulanPSL-2.0，本移植选择Apache-2.0；保留作者、README、全部原始源文件和声明，标准许可全文另附docs/licenses/Apache-2.0.txt（来自apache.org，发布包没有附全文），不改原包校验清单。spin为MIT，另外两包MIT OR Apache-2.0，原许可文本随包保留。项目整体许可证没有擅自改变。

kernel feature `ramfs-probe` 单独启用三个可选直接依赖；默认contest不启用。fs/ramfs_probe.rs只传小尺寸可信路径/长度，真实执行32轮创建、非零偏移写入/补零、截断后增长清零、目录读取、父引用、非空目录拒删、重复创建拒绝、unlink后已有句柄继续读写及最终释放。main在堆初始化后比较全HeapStats前后相等，RV/LA分别实际启动/关机；不靠宿主通过推导裸机可用。

架构取舍：Arc/Weak节点适合open-unlink生命周期，目录/文件接口可与只读卷组成统一节点层；它不携带ArceOS调度器或页表，不必替换已有内核。相比直接移植axfs-ng，依赖和全局状态更少；相比lwext4_rust，当前不引入C/FFI/libc/bindgen闭包。RAMFS只提供内存语义，不能替代需要磁盘持久性的ext4实现。

审查出的投产门槛：上游read/write偏移加法未做边界溢出保护，Vec扩容及Arc/BTreeMap分配是infallible，元数据不含稳定Linux inode/uid/time，根目录`..`需要挂载层语义，create的“先exist再insert”不能作为SMP原子操作。这些是具体缺口，不能仅靠限制文件大小就声称OOM已安全。当前不允许用户请求进入原API；后续受维护的适配/补丁必须保留来源与原版差异，提供真实失败路径和配额/生命周期测试。

下一接口：现FileSystem/Target固定使用ext4 Node，应改为显式卷所有权的统一句柄（Disk或内存节点），由kernel-root文件事件借用挂载命名空间；已有FD的dup/fork共享offset和close-on-exec语义保留。内存FS元数据/数据属于挂载生命周期，须单列持有量和上限，不能要求跨程序持续FS状态每次heap总量相等，也不能把持有缓存隐瞒成已回收。先实现通用/tmp挂载及边界，再接所需root可写策略；不能识别测试名或预填期望内容。

验证：run.5a952832，dirty归档 `6632b28fdd3cc5fbc0ab78a2dc7d83b4c915a64b6152748b3d9c9676a41a11d6`，固定比赛镜像/8CPU16GiB/离线非特权/smp1。默认234宿主、组件235宿主、默认及组件RV/LA Clippy -D warnings、两架构32轮真实操作/HeapStats回收、默认双构建均通过，task/fetch0。首次run.ada6fc3a因heap::stats原cfg未开放ramfs-probe而在目标编译失败，已只补该cfg，失败保留。过滤独立源码/空target验收run.df36756b，dirty归档f2b29cf888b157457680dedcbc5ec0e2a7d1d9904e4eb191d731083870880bf2，21项Linux运行器契约、组件235宿主及该独立树RV/LA真实32轮/HeapStats回收均通过，task/fetch0；不存在靠原target掩盖隐藏文件缺失的情况。

Codex完成源码/许可/依赖审查、探针、服务器验证和文档；没有将移植库或AI工作写成本队开发者独立原创，没有新提交授权，不暂存/commit/push。


提交草案（未获本阶段Git授权，未执行）：

```text
test(fs): exercise imported RAMFS on RV and LoongArch

Vendor unchanged pinned ArceOS RAMFS/VFS and the six-package dependency
closure under the documented license options. Keep it behind a trusted
component-probe feature; no user mount or writable syscall claim.
Exercise actual mutations, truncate/zero-fill, directory errors, open-unlink
lifetimes and heap reclamation on both architectures. Preserve provenance,
complete checksums and hidden-input restoration.

Validation: 234 default/235 component host tests, default/component dual
Clippy, dual bare-metal probes and fresh filtered offline component delivery;
21 Linux harness contracts. Retain the first missing stats-cfg build failure.
No additional official basic/LTP/LA user-test pass is claimed.
Codex audited, integrated, tested and documented; upstream code remains
third-party authored and unchanged. User-exported platform analysis keeps
unknown artifact identities and score separate from baseline checker output.
```
