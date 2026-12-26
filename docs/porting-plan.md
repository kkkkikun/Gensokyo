# 官方参考资源与加速路线（2026-11-22 历史选型归档）

> [!NOTE]
> **历史选型归档**：本文档记录 2026-11-22 阶段对第三方参考组件的评估与取舍过程。最终项目仅保留零修改的 `vendor/virtio-drivers v0.7.5`（MIT 及其离线依赖闭包）并在 `kernel/src/fs/ramfs.rs` 改编了 ArceOS `axfs_ramfs v0.1.2`（Apache-2.0）基础文件字节偏移逻辑；表中评估的 `lwext4_rust`、`rsext4`、`axHAL/PolyHAL`、`lwIP`/`smoltcp` 均**未引入**，双架构驱动、ext4/FAT32/Overlay/VFS 与环回网络栈均由本项目独立实现。完整声明见 [参考与开源来源](references.md) 与 [操作系统设计与分析文档](final-design-report.md) 第十章。

最新公共机制：pipe与真实阻塞恢复已完成，原盘RV两组各25/32；小批原始LTP揭示FS-off导致的浮点启动异常，见stages/2026-11-22-pipes.md。下一FP现场设计优先核对RISC-V规范与现有trap约定；不可只打开FS位、整体拷贝旧内核或忽略fork/双任务隔离。exec/LA链仍为后续主要工作。

最新默认增量层已跨程序持有新增RAM对象，真实原盘RV两组各24/32，见design/root-namespace.md与对应阶段。原文件仍只读，不承担journal/FFI/copy-up范围；下一公共机制优先exec/pipe、早期LTP与LA链，不把复用探针数量当得分。

用户链进展：创建/写入/截断/删除、fork共享挂载/open-unlink与错误回滚已实际运行，见design/writable-files.md。当前/tmp仅显式开发配置、作用域为程序族；下一步是跨程序通用命名空间，不将该临时策略直接设为默认或增加官方计数。

适配进展：有界RAM节点、配额/open-unlink、统一Disk/Memory句柄和显式挂载层已通过服务器双架构门，详见design/bounded-ramfs.md及stages/2026-11-22-bounded-vfs.md。下步接可写syscall与真实用户探针，同时明确跨程序FS持有量；目前默认装载仍只读，尚无新增官方或LTP通过。

用户2026-11-22允许适当移植已有模块。已直接读ref/doc/ref-info.md：该材料允许base OS或模块参考/复制，重点为本队独立增量，并要求来源和许可；其中年份是2025，不能单靠这份旧材料宣称所有本届具体条款已逐项核实。工程叙述建立在真实选型、移植、适配、失败和验证上。

| 候选 | 本轮实际审查 | 决定与边界 |
| --- | --- | --- |
| virtio-drivers0.7.5 | 已在原候选复用，RAM/DMA/队列适配属于本项目 | 保留并推进LA PCI，避免再造设备协议 |
| ArceOS axfs_ramfs/vfs | 原始发布包/commit/声明/依赖和文件代码；本轮双架构可信探针 | 先接可写VFS节点/挂载；需要有界分配、偏移、元数据适配，未接用户syscall |
| lwext4_rust | 本地0.2.0 fork依赖C构建、bindgen/clang、全局C挂载和libc桥，声明GPL-2.0；子模块部分文件另有声明 | 可作后续真正磁盘可写方案；不把混合许可或未审FFI闭包直接当低成本drop-in |
| rsext4 | 本地0.1.0-pre.0，完整块缓存/journal/配置、多许可声明 | 需独立真实盘/崩溃和错误路径验证；不因名字Rust就跳过审查或替换当前已验读取链 |
| axHAL/PolyHAL | 官方清单中的双架构抽象来源 | 下一阶段定向审LA异常入口/返回、用户寄存器ABI和PCI；不整体引入调度/分配框架重写内核 |
| 网络栈 | 官方有lwIP/smoltcp等 | 当前VFS/exec/pipe/LA的公共收益更紧迫，先不扩网络大子系统 |

首轮官网日志确认当前实际smp1、1GiB，RV两个basic组已执行，LA用户路径0。按收益优先处理：可写文件公共机制（牵动mkdir/chdir/openat/close/unlink及mmap输入）、LA用户/PCI执行链、exec/pipe及LTP框架启动；时间/父进程语义等相邻缺口定向修，不假成功。不能把mmap用例文件0字节直接诊断为页表坏，也不能把LA启动当basic通过。

测试循环保持单失败/边界→机制组→核心→里程碑，借用组件也一样。下一批应尽早实际尝试少量原始LTP，允许记录装载/BROK/CONF阻塞，不等待所有basic通过，也不每次全跑LTP。当前没有LTP执行结果，RAMFS组件探针不是LTP或新增评分。

当日已完成第一组件源码闭包和双架构运行基线，详见design/ported-ramfs.md。官网日志比较见stages/2026-11-22-first-platform.md。后续阶段按可审阅diff、真实服务器证据、来源/AI/文档和独立提交授权推进；不擅用原候选发布许可提交新模块。
