# fork ENOMEM 实证定位与 ELF 生命周期所有权收口

2026-11-23，Antigravity（Gemini 4 Hydrogen）。本设计基于服务器实证遥测与源码审查推进，由 AI 协助完成定位、所有权重构与反例构造；开发者未被描述为已独立掌握。具体运行与日志证据见[本轮阶段记录](../stages/2026-11-23-elf-lifetime.md)，不将小批测试通过外推为正式比赛或 LTP 评分。

## 问题定位与实证依据

在接手点（`run.9c0f06be`）的六项原始 LTP 探测中，两项 `exit01`、两项 `getppid01` 与 glibc `getpid01` 均退出 `0` 且主体输出 `TPASS`，唯独 `/musl/ltp/testcases/bin/getpid01` 在测试主体 `fork()` 阶段报 `getpid01.c:28: TBROK: fork() failed: ENOMEM (12)` 失败。

为避免凭猜测放大 `2 MiB` 内核堆或按测例名特判，先在第一阶段接入两类无侵入实证观测：

1. **区分物理页框不足与堆元数据分配失败**：
   - 在 [paging.rs](../../kernel/src/mm/paging.rs) 中将页表堆元数据分配失败独立为 `PageError::OutOfMemory`，与代表 `FramePool` 物理页框耗尽（及探测限额归零）的 `PageError::NoFrames` 区分。
   - 在 [user.rs](../../kernel/src/mm/user.rs) 的 `OwnedTableStore::allocate_table` 将 `self.pages.try_reserve(1)` 失败映射为 `PageError::OutOfMemory`，同时提供 `UserAddressSpace::pool_free_frames(&self) -> usize` 供 `fork` 失败采样。
   - 在 [file.rs](../../kernel/src/file.rs) 的 `memory_inner` 保持 `UserError::Page(PageError::OutOfMemory) => -12`。
2. **记录内核堆峰值与 `fork` 失败分类**：
   - 在 [mm/heap.rs](../../kernel/src/mm/heap.rs) 增加 `min_free: usize`、`Heap::peak_used(&self)` 与 `Heap::reset_peak(&mut self)`（保持现有 `HeapStats` 字段与 `Debug` 输出格式不变），通过 [heap.rs](../../kernel/src/heap.rs) 暴露给 ELF 启动入口。
   - 在 [process.rs](../../kernel/src/process.rs) 增加 copy-only 的 `ForkFailKind` / `ForkFailures`（涵盖 `signal`、`files`、`data-frames`、`table-frames`、`vm-metadata`、`table-metadata`、`capacity`、`tid-fault` 与失败瞬间的 `last_fail_free`、`last_fail_largest`、`last_fail_frames`）。`Family::fork` 仅做整数记录，待 `process::run` 正常返回后由 [user_elf.rs](../../kernel/src/user_elf.rs) 与 [disk_elf.rs](../../kernel/src/disk_elf.rs) 输出诊断摘要，不在 trap/异常路径执行堆分配或串口打印。

在服务器快照 `run.dbecaa2c` 重跑同一六项 LTP 探针，直接观测到 `musl/getpid01`（`case-01.serial.log`）的失败现场：

- `fork failures` 精确报告 `vm-metadata=1`，其余分类（`signal`、`files`、`data-frames`、`table-frames`、`table-metadata`、`capacity`、`tid-fault`）均为 `0`；失败瞬间可用物理页框仍高达 `fail-frames=260408`，排除了物理内存耗尽与 FD/signal 配额拒绝。
- 进入 `Family::run` 前可用堆仅 `before-family-free=334448`（约 1.68 MiB 已占用于 2 MiB 内核堆），整轮峰值 `peak-used=2091504 / 2097152`（99.7%）；第二次 `fork()` 失败时刻仅剩 `fail-free=19936`、`fail-largest=12432`。
- 对照代码路径可见：此前 `disk_elf::run_path` 将 `791880 B` 主 ELF `Vec<u8>` 以 `&[u8]` 借用传入 `user_elf::run_bytes`，且 `user_elf::run_bytes` 将 `/lib/ld-musl-riscv64.so.1` 字节缓冲区同时保留至 `process::run` 结束；进入 `Family` 时两份 ELF 原始内容仍在堆上并存，随后 `family.slots.try_reserve_exact(64)` 与首个子进程空间即耗尽剩余连续堆块。对照组 `musl/exit01` 即使只运行单进程退出，峰值亦达 `2094256 / 2097152`（仅余 `2896 B`）。

## 所有权设计与生命周期边界

问题根因是装入主程序与动态解释器后，其原始 ELF 字节缓冲区及解析结果未与运行态地址空间分离生命周期，跨过了 `Family::run` 边界。设计改造如下：

1. **按值移交而非借用保留**：[user_elf.rs](../../kernel/src/user_elf.rs) 的 `run_bytes` 改为按值接收 `bytes: Vec<u8>`，由 `run_image` 与内部准备函数 `prepare_image` 独占生命周期；[disk_elf.rs](../../kernel/src/disk_elf.rs) 在读出主 ELF `bytes` 后直接移交所有权，不再持有任何跨 `process::run` 的 `Vec<u8>`。
2. **串行装载、两阶段提前释放**：在 `prepare_image` 中严格按序执行：
   - 解析主 ELF 头与程序段 `program = parse_image(&bytes, ...)`，校验静态地址分布、页对齐与权限限制；
   - 创建 `UserAddressSpace` 并将主程序全部 `PT_LOAD` 段字节拷入各自独立的 `FramePool` 物理页；
   - **立即调用 `drop(bytes)`**，保证主 ELF 原始 `Vec<u8>` 在调用 `read_interpreter(filesystem, path)` 读取动态解释器前已被完全归还给内核堆，使主 ELF 与解释器缓冲在 2 MiB 堆上零重叠；
   - 若存在 `PT_INTERP`，在局部词法作用域内读取解释器 `image: Vec<u8>` 与解析结构 `parsed: Program`，校验不与主程序重叠、校验页映射限制并将解释器段拷入物理页，记录 `base`、`entry`、`interp_low` 后随作用域结束立即 `drop(image)` 与 `drop(parsed)`。
3. **校验完成后再发布有效镜像并构建运行栈**：
   - 在解释器（如有）与主程序段全部完成检查、映射并释放字节缓冲之后，`prepare_image` 才输出 `Gensokyo: user elf: the image is valid...`，构造初始用户栈并显式 `drop(program)`，最终只返回 `PreparedImage { space, entry, stack, free_before }`。
   - `run_image` 拿到 `PreparedImage` 后再启动 `watchdog::arm`、`tasks.spawn_supervised`、`ReadOnlyProc::new` 与 `process::run`。进入用户运行与 `fork` 调度期后，内核堆不再持有一字节主 ELF 或解释器文件映像。

## 关键不变量与边界

- **异常路径零泄漏与失败日志一致性**：若主程序解析失败、段映射到一半发生页表/物理页框失败、或解释器路径查找/解析/段映射失败（包括 `rejected=interpreter path lookup failed` 等既有路径），错误均在 `prepare_image` 返回，未打印 `the image is valid`，且尚未启动任务监督器与看门狗；局部 RAII 释放全部已分配用户页与内核堆对象。
- **不以静态常量修改掩盖设计缺陷**：保留 `2 MiB` 内核堆总量、[process.rs](../../kernel/src/process.rs) 的任务槽位模型、以及既有 `FramePool` / `namespace Drop` 完整 `HeapStats` 平衡检查，不针对特定程序名、参数或栈/堆常数做特例退让。
- **明确适用范围与保留限制**：
  - 本改造收口启动阶段 ELF/解释器缓冲占用，使典型动/静态 RISC-V ELF 在 `Family::run` 前恢复至 ~2.06 MiB 以上可用堆；单进程默认内联 `[Option<Descriptor>; 128]` FD 表、`528 B` 上下文及 `family.slots` 预保留仍决定极端大量并发子进程上限，属于后续进程结构演进边界而非本阶段强行改动范围。
  - 当前 `user_elf` / `disk_elf` 仅用于 RISC-V 64 用户路径；LoongArch 64 用户态、PCI 设备驱动、`execve`、`mount`/`umount`、`times` 与更广泛的信号/线程语义仍未实现。
