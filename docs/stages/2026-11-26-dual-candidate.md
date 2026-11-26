# 2026-11-26 双架构候选冻结与原盘 LTP 入口

## 冻结范围

在 HEAD `572f673fac35421ba259ad7d90bd52814f874935` 核对交接锚点的 48 个文件指纹与空暂存区。冻结 Git 已跟踪的可见交付文件和以下八个未提交阶段文档，按记录模式复制文件，排除隐藏路径、连接配置、日志、生成物和已有空文件 72、73。八阶段的代码、探针、VFS 和共享文档沿原顺序保留。共享文件的每段历史验收用其阶段页和对应归档审阅。入口集成作为另一个审阅单元。

1. [FD 生命周期探针](2026-11-25-fd-dup.md)
2. [定位向量 I/O v2](2026-11-25-vector-v2.md)
3. [路径截断](2026-11-25-path-truncate.md)
4. [RAMFS 预分配](2026-11-25-fallocate.md)
5. [RAMFS 同步](2026-11-25-file-sync.md)
6. [文件系统容量统计](2026-11-25-statfs.md)
7. [资源用量查询](2026-11-26-getrusage.md)
8. [私有 mm clone3](2026-11-26-clone3.md)

冻结源码归档 `logs/candidate-2026-11-26.RLEd2DuW/source.tar.gz`，SHA256 `9f2efe0cb713f4b2e5745ab7152c5a35e9ea3b847cb5513caa671d7f1fe3f10f`。逐文件指纹在 `logs/candidate-2026-11-26.RLEd2DuW/manifest.json`，共 1208 个文件。入口集成后的独立归档 `logs/candidate-2026-11-26.RLEd2DuW/entry-source.YTSi6VWF.tar.gz`，SHA256 `e13418351ec218a7b07cca6b9caee88970f3ff6b091fc4d44db336111302b1d4`，差异为 11 个相关文件，逐文件清单 `logs/candidate-2026-11-26.RLEd2DuW/entry-manifest.json`。两份归档均为未提交源码，未改写原工作树的八阶段成果。

## 协议和入口

本届 2026 中西部与华南区域赛技术方案（2026-10-10）规定自动评测平台按指定版本构建并加载基准。首轮本届用户提供的官网日志确认双架构 QEMU、1 GiB、SMP 1，RV64 为 VirtIO-MMIO，LA64 为 VirtIO-PCI。公开访问的当前评测页未返回评测协议正文，所以没有独立核对登录后的评分器。从已校验的 RV64/LA64 发布原盘只读提取四份 LTP 脚本，确认 `ltp-musl` / `ltp-glibc` 的分组边界、`RUN LTP CASE` 和结束时携带实际返回值的 `FAIL LTP CASE`。最后这个前缀在原脚本中也用于返回 0。四份脚本及散列在 `logs/candidate-2026-11-26.RLEd2DuW/protocol`。试跑采用只读盘。

默认比赛启动保留 basic 两组。新增 `group-ltp` 对每种 libc 选择 `exit01`、`fdatasync01`、`futex_wait02`、`getpid01`、`getppid01`、`poll01`、`preadv201` 和 `pselect02`。运行目录是各 libc 根，argv[0] 使用脚本的相对路径，实际 ELF 按原盘绝对路径加载。程序输出保留，结束标记使用实际退出码，拒绝、超时与信号分别记录，整个组串行。缺少 ELF 的探查不产生成功标记。原盘 LTP 的 22–23 块索引目录改走有界 HTree 查找，只读根指向的一级叶块。有深度 1 的目录 extent 树按已验证的物理范围映射。原目录枚举及普通文件的 extent 策略保持。musl 解释器通过只读文件绑定解析到同一原盘的 libc.so。LA64 glibc 的组配置将 `LD_LIBRARY_PATH=/glibc/lib` 加入启动栈，复用原 exec 的参数与环境编码。ELF、库和镜像保持原字节。

## 学校服务器验收

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，nightly-2025-05-20、QEMU 10.0.2、容器 8 CPU / 16 GiB、guest 1 GiB / SMP 1、离线非特权。两次分别从空缓存离线构建，并按表串行执行。冻结矩阵 `run.nk0mnCUl` 通过 307 项宿主测试，入口集成 `run.OUXVQt2c` 通过 310 项。两次均通过 29 项脚本测试、四组 Clippy 和双构建。新增三项宿主反例覆盖名单、文件绑定和索引目录。初跑合成目录夹具的旧高位未清零导致失败，修正夹具后通过。原始失败日志 `logs/candidate-2026-11-26.RLEd2DuW/entry-host-initial.log`。第一次原盘入口运行 `run.vxq5DvbY`（归档 `4200a6250cdb8180544eb7efeab6aa409b7501e521042045be8c688da3e4ad48`）RV64 16 项与 LA64 musl 8 项退出 0，LA64 glibc 8 项因动态链接器未找到原盘的 libc.so.6 退出 127。任务外层成功不代表逐项成功。后续用显式的原盘库路径修复并重跑两架构。

| 架构 | 冻结原盘 basic | 冻结 LTP 子集探针 | 集成后原盘 basic | 集成后原盘 LTP |
|---|---|---|---|---|
| riscv64 | musl/glibc 各 30/32 | 16/16 退出 0 | musl/glibc 各 30/32 | 16/16 退出 0，230 TPASS |
| loongarch64 | musl/glibc 各 30/32 | 16/16 退出 0 | musl/glibc 各 30/32 | 16/16 退出 0，230 TPASS |

- 冻结矩阵先串行运行两架构原盘 basic，再串行运行两架构的代表性原始 ELF 子集。子集使用独立根盘适配，保留原 ELF/库并明确记录。两架构冻结候选的默认产物在探针前后哈希一致。工作负载和证据在 `logs/candidate-2026-11-26.RLEd2DuW/matrix.sh` 与 `logs/remote/run.nk0mnCUl/`。
- 集成后使用默认比赛入口直接运行两张原盘，分别执行 66 个 basic 程序（含辅助）与 16 个 LTP ELF。每个架构共 82 次程序执行。原盘前后 SHA 一致，32 个选中 ELF 的指纹与冻结子集逐项相同，分组与逐项标记严格配对，QEMU 正常关机，资源审计平衡。工作负载和证据在 `logs/candidate-2026-11-26.RLEd2DuW/entry-check.sh` 与 `logs/remote/run.OUXVQt2c/`。本地逐项验证结果 `logs/candidate-2026-11-26.RLEd2DuW/verified-matrix.json`。
- Basic 使用原发布 ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538` 的固定 checker 离线裁定。两套 libc 均只保留 `mount`、`umount` 失败。两张原盘没有第二分区，实际挂载依赖 /dev/vda2。RV64 的代表性 LTP 仍有若干 103 号调用审计，保留在逐项 JSON。
- 本轮没有全量 LTP 或线上评测。稀疏、线程等未选测试不计入这些覆盖结论。暂存区为空，未提交、推送或发起官网评测。

## 入口提交草案

```text
feat(boot): run a verified LTP selection from the original contest disks

Select a bounded list of existing ELF names. Resolve indexed ext4 paths
and bind the original musl interpreter. Emit the disk script's group
and case markers with observed results.

Verified the frozen two-architecture matrix (run.nk0mnCUl) and the default
integrated entry (run.OUXVQt2c). Basic remains 30/32 per libc and architecture
on release disks. The selected LTP applications exit zero in both
architectures. Online adjudication and full LTP were not run.

Codex organized the snapshot, implemented and tested the boot, namespace
and lookup changes, and verified the evidence against original assets.
```

## 本次发布整理

用户确认将八阶段与入口改动拆分提交，并允许推送比赛仓库 main。每个功能单元使用原阶段归档取出实际代码，文档保留原始历史。各中间树独立执行 29 项脚本测试、格式、宿主测试、默认和比赛配置的 RV64/LA64 Clippy 与双构建。原始远程日志仅对应其源码归档。此轮未重新运行整盘和全量 LTP。

| 功能提交 | 宿主测试数 | 对应阶段服务器运行 |
|---|---:|---|
| `test(fs): cover descriptor replacement on both architectures` | 304 | `run.A0aCUXGD` |
| `feat(fs): handle native preadv2 and pwritev2 offsets` | 304 | `run.psIf1Vno` |
| `feat(fs): truncate writable files by pathname` | 304 | `run.zKqSDZXq` |
| `feat(fs): reserve RAM file space with fallocate` | 305 | `run.4QLso28f` |
| `feat(fs): sync RAM files and directories by descriptor` | 305 | `run.hO0yEMUv` |
| `feat(fs): report live RAM and read-only ext4 filesystem statistics` | 306 | `run.I0F785Uc` |
| `feat(task): report live and reaped usage through getrusage` | 307 | `run.wcQJQGN1` |
| `feat(task): support private SIGCHLD fork through clone3` | 307 | `run.3xTLTXJo` |
| `feat(boot): run a verified LTP selection from the original contest disks` | 310 | `run.OUXVQt2c` |

末端提交中的功能代码和启动配置保留验收候选，Git 只按既有规则规范化换行。官网发起由用户负责。Codex 审核阶段边界、独立构建、撰写提交说明并负责经授权的 Git 发布。
