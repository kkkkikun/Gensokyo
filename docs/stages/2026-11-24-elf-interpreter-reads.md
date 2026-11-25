# 2026-11-24 ELF 解释器分段读取（未提交）

前序 LA 官方原盘的 66 个 ELF 都已找到解释器，随后被整文件 1 MiB 限制拒绝。原 loader 1,385,368 B，两个 PT_LOAD 文件内容共 165,608 B，固定发布资产与证据见[原盘阶段](2026-11-24-la64-release-basic.md)。

[设计](../design/elf-interpreter-reads.md)记录共享验证器、只读范围、VFS 节点、加载时序与失败回收。主 ELF 路径仍受原 1 MiB 限制，解释器按真实文件范围验证，逐页读取最多 4 KiB。内核堆仍 2 MiB，初始总页预算仍 256。LA 和 RV 共用代码，架构、布局、权限与页预算在新地址空间发布前验证。两个新增宿主测试检查远处程序头阅读范围、溢出、截断段和后端错误。原自编解释器探针加上非映射尾部至 2 MiB，另加入有头表但缺少段内容的截断反例。没有使用第三方实现或改写原测试输入。

## 固定学校服务器定向证据

WSL `bash scripts/remote.sh interpreter-check`，`run.DyDxEJ3X`，dirty 源码归档 SHA256 `df8d49a2e24b27a2d6c402343bbc88ad9bceab3caef7f15f83af6dec3a82c0a9`，任务和取回均为 0。保持固定镜像、8 CPU/16 GiB、离线非特权、nightly-2025-05-20、QEMU 10.0.2、guest 1 GiB/smp1。

- `make check` 通过，共 293 宿主测试。双架构默认及 contest Clippy 均通过。
- `logs/elf-chain.ADL1Fy2G/serial.log` 记录 RV 自编 2 MiB 解释器实际进用户态、验证 auxv 后跳转主程序并 exit0。缺失文件和截断段分别得到明确拒绝（`SegmentOutOfFile`），三次帧、任务、堆回收均平衡。正例 heap peak-used 300496，内核总堆 2097152。
- `logs/exec-probe.Rt0vTNUw` 的失败隔离及替换事务通过，`logs/contest-boot.W7XHutbW` 的双架构正常盘、空盘、无盘通过。LA 这里跑的是自编静态夹具每组 7 项。
- 默认内核 SHA256 分别为 RV `8a426f72e2e1f28d25f23b202a1c765e8c0d84a5a191b63190872d88a51770b0` 和 LA `2c36af5173c9b5b912806635c3bea6324b14bcb1e72ffbc49ee921ccb22fc367`。本地额外跑了 29 项 Python，全部通过。

## 官方 LA 原盘

`bash scripts/remote.sh la-platform-probe run.RDUEbjw6` 复用并校验同一压缩件后在新快照独立解压、构建和运行。`run.9jJcMAvI` dirty 源码归档 SHA256 `34b7d840ec27efaf3e8475b45f09444a7e2786b720cd6f4278d6108a35b0dbc3`，任务和取回均 0。两架构默认产物逐字节对比与定向门一致。

原始证据见 `logs/remote/run.9jJcMAvI/logs/platform-probe.WgOqgd1w/`。原盘 raw SHA256 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50` 在前、后及基线均相同，和上一轮 66 个执行路径、抽查 12 个 ELF 的 SHA 逐项对应。串口 SHA256 `779dd5a8c950b3b0a3bf619e9cb1c56803252e9996dbb4c1bebebda2bdfa1503`。66 个程序（含两个 `test_echo`）都从实际解释器入口 `0x2001579c` 进入用户态，64 个 exit0、2 个非零退出。无装载拒绝、用户故障、超时或完整性问题。帧、任务和最终 namespace 堆平衡，用户族报告的最高内核堆用量为 390320 B。

离线 checker 固定 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`。使用 `python3 -B scripts/adjudicate-platform-basic.py <原盘 summary.json> tests-artifacts/platform-source-pre-20250615`，证据在上述目录的 `adjudication-043922f5/`。每组 **30/32 通过**，包括 `execve`、`fstat` 和 `times`。两组均仅 `mount`、`umount` 失败。`mount` 退出 -100，`umount` 虽 exit0，但前置 mount 返回 -38，未触发真正卸载，checker 拒绝。四个程序均记录一个未支持的调用 40。涉及 `/dev/vda2` 和 vfat 的真实挂载仍未实现。checker 退出 1 保留失败，未提交比赛平台。

本轮未跑全 LTP、RV 原盘或全 smoke。RV 覆盖实际解释器链、exec 事务及静态双组回归，旧 LA NX XFAIL 保留。工作区已有未提交成果完整保留，未暂存、提交或推送。Codex 完成本轮代码、探针、验证及文档。

提交草案 `fix(elf): stream interpreter segments within the startup page budget`。正文应记录文件长度与堆需求分离、读取范围和失败回收、真实原盘 30/32×2 及未覆盖范围。
