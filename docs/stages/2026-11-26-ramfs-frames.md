# 2026-11-26 RAMFS 物理帧载荷

在同一工作树以 `67a6aff41c8e77cb961b40c731bbc1d44df5802f` 和既有未提交 Phase 1b 为基础，迁移内核实际运行的 RAMFS。原文件连续缓冲和首次共享映射转换都使用固定 2 MiB 堆，文件载荷与进程、FD 和映射元数据争用同一空间。

- `memory::pin_pool` 在单 hart 引导阶段一次性发布唯一的 `FramePool`。池在保留的内核静态区，`SharedPage` 本身持有 `OwnedFrames`。RAMFS 正常挂载用帧后端，宿主夹具与堆 OOM 对照使用同一分页算法的堆页后端。内核堆继续持有目录项、页向量和 `Rc` 元数据。
- `RamFs::set_capacity` 先检查按页舍入的配额，以临时所有权收集新增页，全部成功才修改 inode 容量和账本。现有 512 KiB 卷与 128 KiB 单文件默认配额保持。`KEEP_SIZE` 分配计入物理容量及 `st_blocks`，读和映射可见范围按逻辑 EOF。缩短文件归还完整尾页并清零保留页尾，扩展时清除映射曾可写的旧 EOF 尾部。
- `Handle::shared_pages` 引用 FD 读写使用的同一物理页。取消目录项、关闭 FD 或 fork 后单次解除映射，都只释放自己持有的引用。映射 lease 保留 inode 和配额直至最后一份引用销毁。有活跃映射时改变 EOF 仍返回 `EBUSY`，整页越过 EOF 保持原 `SIGBUS` 行为。
- RV64 沿用物理 RAM 恒等映射，LA64 通过高半区直映访问页。两架构统一走 `IdentityRam` 清零、`OwnedFrames` 回收和同一 RAMFS 账本。每族记录原始 `free` 和 RAMFS 帧，比较两者总量以检测未归属页。namespace 销毁后再比较实际空闲帧与堆统计。

## 冻结验证

`bash scripts/remote.sh ramfs-frame-check` 在固定竞赛镜像和 `nightly-2025-05-20` 串行完成 `run.XP1lsSe3`，任务和证据取回状态均为 0。未提交源码 SHA-256 为 `451a28202ee98a266a89a2be1b0db1b7f62ec35c31cbbc2eea068f6f5c97a858`。本轮只使用自制小盘与无盘探针。

- `ramfs-probe.LErktZL7` 在两架构真实持有 3 MiB 载荷（768 个帧），核对额外一页被配额拒绝、共享物理地址、`KEEP_SIZE`/EOF 边界、缩短后仅剩一帧及最后一个映射释放后的帧/堆恢复。3 MiB 使用探针专用配额。保留原堆后端部分分配失败回滚测试。
- `msync-probe.WZkiBNjn` 在 RV64 和 LA64 验证真实用户别名、FD/映射可见性、私有映射与 fork 隔离及释放。`shared-probe.cNjzvxqS` 另核对 RV64 的 EOF fault 与权限。`persistent-probe.mmJ5is4F` 的 `create_state` 空闲帧 `260902→260901`，RAMFS `0→1`，二次启动读回同一 inode，卸载时纯空闲帧恢复 `260902`。
- 314 项默认宿主测试、316 项 `ramfs-probe` 宿主测试、默认双架构 Clippy 和双构建通过。证据在 `logs/remote/run.XP1lsSe3/`。本次没有强制耗尽整机 FramePool，物理配额拒绝与可回收分配在探针覆盖范围内。
