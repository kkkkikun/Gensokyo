# fork ENOMEM 实证定位与 ELF 生命周期收口阶段

2026-11-23，Antigravity（Gemini 4 Hydrogen）按交接指令于 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的同一工作树接手 Codex（`job-control` 阶段之后），保留全部未提交修改与历史运行证据，未执行 `git add`/`commit`/`push` 或平台在线提交。设计与取舍见[生命周期所有权设计](../design/elf-lifetime.md)；本阶段全部构建与运行均在 dirty 工作树下完成，不用 HEAD 冒充被测源码。

## 问题排查：实证区分 fork ENOMEM 来源

接手基线中，六项原始 LTP ELF 在 `run.9c0f06be` 五项退出 `0` 且主体输出 `TPASS`，仅 `/musl/ltp/testcases/bin/getpid01` 在 `getpid01.c:28: TBROK: fork() failed: ENOMEM (12)` 失败。未改动 `2 MiB` 堆上限或按测例名特判，而是先增加两类精确观测：

1. 将页表堆元数据分配失败在 [paging.rs](../../kernel/src/mm/paging.rs)、[user.rs](../../kernel/src/mm/user.rs) 与 [file.rs](../../kernel/src/file.rs) 中独立为 `PageError::OutOfMemory`（区别于物理页框不足 `PageError::NoFrames`），并在 `UserAddressSpace` 暴露 `pool_free_frames()`。
2. 在 [mm/heap.rs](../../kernel/src/mm/heap.rs) 与 [heap.rs](../../kernel/src/heap.rs) 增加 `min_free` 峰值水位线统计（`peak_used` / `reset_peak`）；在 [process.rs](../../kernel/src/process.rs) 增加 `ForkFailKind` / `ForkFailures`（`signal`、`files`、`data-frames`、`table-frames`、`vm-metadata`、`table-metadata`、`capacity`、`tid-fault` 及失败瞬间堆/页框快照），由 [user_elf.rs](../../kernel/src/user_elf.rs) 与 [disk_elf.rs](../../kernel/src/disk_elf.rs) 在 `process::run` 返回后输出。

快照 `run.dbecaa2c`（`logs/ltp-probe.SusGZV8g`）实测结果证伪了物理帧不足与 FD/signal 表拒绝猜想，定位了实际堆占用：

- `musl/getpid01`（`case-01.serial.log`）：`fork failures` 为 `vm-metadata=1`，其余 7 类均为 `0`；失败点物理空闲页框高达 `fail-frames=260408`，而可用堆跌至 `fail-free=19936`、`fail-largest=12432`。
- 关键水位对比：进入 `Family::run` 前可用堆仅 `before-family-free=334448`（约 `1.68 MiB` 在 `2 MiB` 堆上已被占满），整轮峰值 `peak-used=2091504 / 2097152`（99.7%）；同期 `musl/exit01` 峰值已达 `2094256 / 2097152`（仅余 `2896 B`），`glibc/getpid01` 进入前可用 `1051040`、峰值 `1446720`。
- 结合源码确认主 ELF（`musl/getpid01` 为 `791880 B`）与动态连接器 `/lib/ld-musl-riscv64.so.1` 两份字节缓冲此前同时跨 `process::run` 滞留于 `2 MiB` 堆，加之 `family.slots.try_reserve_exact(64)`（含内联 `128` 槽 FD 表的任务槽数组）与首个子进程创建即耗尽连续块，在第二次 `fork()` 时触及 `vm-metadata` 的 `UserError::OutOfMemory`。

## 修复实现与自构造反例

- **生命周期所有权收口**：将 `user_elf::run_bytes` 改为按值接收 `bytes: Vec<u8>`，在 [user_elf.rs](../../kernel/src/user_elf.rs) 引入 `prepare_image` / `run_image` 与 `PreparedImage`；主 ELF 段映射至 `FramePool` 后立即 `drop(bytes)`，再调用 `read_interpreter`；动态解释器 `image: Vec<u8>` 与 `parsed: Program` 在局部作用域校验重叠并映射后立即释放；全部检查与释放完成后方才打印有效镜像日志、构造初始栈、`drop(program)` 并移交 `PreparedImage` 给 `run_image` 与 `process::run`。对应更新 [disk_elf.rs](../../kernel/src/disk_elf.rs)。
- **大型 ELF 并发 fork 用户反例**：新增 [elf-lifetime.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/elf-lifetime.c)（编译后 `953896 B` ELF），创建 `pipe2` 同步栅栏并发分叉 `36` 个常驻子进程并回收，在旧借用滞留模型下在 2 MiB 堆内必然失败；同步在 [abi-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/abi-probe.sh) 与 [check-abi-probe.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-abi-probe.py) 增加硬性门槛（`elf_lifetime` 进入 `Family` 前可用堆 `> 1,900,000`、整轮峰值 `< 1,400,000`、0 次 fork 失败，且明确核对 `abi_compat` 既有故意触发的 `tid-fault=1`）。
- **宿主单元测试补充**：在 `mm::paging`、`mm::user`、`mm::heap` 补齐 `PageError::OutOfMemory` 传播与 `peak_used`/`reset_peak` 断言，保持原有 `266` 项以上测试口径透明。

## 源码快照、失败留痕与实际验证

固定镜像：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。以下保留本阶段全部失败尝试与最终同态（同最终代码）验证日志，不隐藏中间错误：

| 快照 / 归档SHA256 | 命令与结果 |
| --- | --- |
| `run.pKzuBJ3v` / `1b66b3b8f2840f688a2d72754dc6fe00c60c02f52899d8ff17b16517697d0719` | Stage A `make check` 通过（`266` 宿主单测），Status `0`。 |
| `run.dbecaa2c` / `2d028079fdd84ae477c71764072f05227dce67d5be31de0d53182c2061bdb5a2` | Stage A `bash scripts/ltp-probe.sh`（资产 `run.adadeec1`），实证捕获 `musl/getpid01` `vm-metadata=1`、`peak-used=2091504`、`before-family-free=334448`、`fail-frames=260408`，Status `0`。 |
| `run.tH0g6dS6` / `3e030de878014f2bac14e08940e805d70dddb06c8be38678f25a60fc6f89e9f9` | Stage B 初版 `make check` 失败（Status `2`）：`rustfmt` 格式不通过，留存失败日志后修正。 |
| `run.Mkjxwsg0` / `09f53694f483f4b5c11d079ad512badd52f7999f5aa21b677a547ec47df73c4c` | Stage B `abi-check` 编译失败（Status `101`）：`prepare_image` 重构期间 `filesystem` 借用规则调整，留存。 |
| `run.1iaaQ5lg` / `948b6de2502c384985a213a58a3e84ca5e771ce2f7a5bdb9f8c39ba4f07b6df` | Stage B `abi-check` Clippy 失败（Status `101`）：`manual_inspect` 与 `unnecessary_cast` 告警阻断 `-D warnings`，留存。 |
| `run.repru2bc` / `a7591f59da21d4f0e044fb4a99ba58828e9889093e860ab2b8c3a43ad12221ab` | Stage B `abi-check`（Status `1`）：`elf_lifetime` 已以 `before-family-free=2073056`、`peak-used=1075824`、`children=36 reaped=37` 通过，旧检查脚本未容忍 `abi_compat` 故意注入的 `tid-fault=1`；随即将该断言改写为精确校验 `tid-fault=1`。 |
| **`run.BXyROK3s`** / `c6c172251a1b4e18f301a20ed41dcfbb8e6c686d2182dddd98381ee2e97a573d` | **最终树 `abi-check`** 通过（Status `0`）：`fmt`、`266` 宿主单测、默认与 `contest` 双 Clippy、含 `elf_lifetime`（`953896 B`, 36 子进程）与 `abi_compat` 的 `abi-probe`、`pipe`/`metadata`/`fd`/`fp`/`process` 探针、`make all`。 |
| **`run.kFbpuZ8A`** / `c6c172251a1b4e18f301a20ed41dcfbb8e6c686d2182dddd98381ee2e97a573d` | **最终树 `elf-chain`** 通过（Status `0`）：RV `contest` Clippy、`elf-chain-probe.sh`（PIC 解释器链接与 `missing_interp` 错误清理）、`make all`。 |
| **`run.Yi3oFlh7`** / `c6c172251a1b4e18f301a20ed41dcfbb8e6c686d2182dddd98381ee2e97a573d` | **最终树 `job-check`** 通过（Status `0`）：`fmt`、`266` 宿主单测、默认与 `contest` 双 Clippy、`job`/`process`/`shared`/`abi`/`fp` 探针、`make all`。 |
| **`run.mrsb8Lju`** / `c6c172251a1b4e18f301a20ed41dcfbb8e6c686d2182dddd98381ee2e97a573d` | **最终树 `smoke`** 通过（Status `0`）：QEMU 46 passed + 2 已知 `loongarch64/paging-noexec` XFAIL，RV `user-probe` 2 passed（release + debug 3 轮 12 场景），`nested-trap` 1 passed，ELF 检查与 `contest` RV/LA 构建。 |
| **`run.f3886909`** / `198f3307ccb0f8541f541be69aa2e9468e566600fbddf3c7c17e89faf98724cc` | **最终树 `ltp-probe`**（资产 `run.adadeec1`，Status `0`，`logs/ltp-probe.7cSwfgdg`）：subset 盘前后 SHA 不变，`integrity_problems: []`；**六项原 LTP ELF 全部退出 `0` 且主体 `TPASS`**。 |
| **`run.d5102f17`** / `ba063d065deb8dc0313549722f46da8527f405b5ca82d039e03e9ec8bd51424d` | **最终树 `platform-probe`**（资产 `run.adadeec1`，Status `0`，`logs/platform-probe.ZbKapNGj`）：原 `basic` 盘前后 SHA 不变，`integrity_problems: []`，`balanced=true`，`{"exited_zero_unjudged": 62, "failed_exit": 4}`；离线 matching checker 判定（`adjudication-abf90a3e`）两组各 `28 passed / 4 failed`，无回退。 |

上述六组最终运行产物由 `sha256sum` 独立核对，默认镜像逐字节一致：
- 默认 `kernel-rv` SHA256：`d01a7b2bfd61b89577da53732e2b93f8850a903d8c699d5667683cd33bbee6e4`（六个 run 全部一致）
- 默认 `kernel-la` SHA256：`72760cc7e878cd2bd36c25b0b98d884a812d9b8e5cf230b1e6e3cfc08075b4d8`（六个 run 全部一致）
- `ltp-probe` 专用引导计划镜像 `kernel-rv`（见 `inputs.sha256`）：`bcad6e8df5ecf0fac6c1703bd606a0566d6c8d5a04b318a47190b0bdeae516e7`

## 六项原 LTP ELF 与原始 basic 盘对照

### 六项原 LTP ELF（`run.f3886909`，subset 环境，非官方完整环境）

- `subset.img` 前后 SHA256 同为 `6274c147cbd5e6ec8e26c233d46e9b7d2157bfeb19740b7bc31ee54dcc40900b`，`integrity_problems: []`，`ltp_verdict: not_adjudicated`，`ltp_pass_count: null`，`platform_score_confirmed: false`。

| 原程序 | 结果 | 堆峰值变化（对比 `run.dbecaa2c`） | 备注 / unsupported |
| --- | --- | --- | --- |
| `/musl/ltp/testcases/bin/exit01` | `exited=0`, `TPASS` | `before-family-free=2062384`, `peak-used=956480`（原 `2094256`） | `unsupported=0`, `frames=260930->260930` |
| `/musl/ltp/testcases/bin/getpid01` | `exited=0`, `passed=100 failed=0 broken=0` | `before-family-free=2062384`（原 `334448`），`peak-used=956480`（原 `2091504`） | `children=101 reaped=102`, `0 fork fail`, `unsupported=[3, 103, 227]`, `frames=260930->260930` |
| `/musl/ltp/testcases/bin/getppid01` | `exited=0`, `TPASS: getppid() returned 106` | `before-family-free=2062256`, `peak-used=956608` | `unsupported=[3, 103, 227]`, `frames=260930->260930` |
| `/glibc/ltp/testcases/bin/exit01` | `exited=0`, `TPASS` | `before-family-free=2068384`, `peak-used=916944` | `unsupported=[1, 278, 278]` |
| `/glibc/ltp/testcases/bin/getpid01` | `exited=0`, `passed=100 failed=0 broken=0` | `before-family-free=2068384`（原 `1051040`），`peak-used=891104`（原 `1446720`） | `children=101 reaped=102`, `unsupported=[4, 278, 227]` |
| `/glibc/ltp/testcases/bin/getppid01` | `exited=0`, `TPASS: getppid() returned 212` | `before-family-free=2068384`, `peak-used=890736` | `unsupported=[4, 278, 227]` |

### 原始 `basic` 发布盘（`run.d5102f17`）

- 原始镜像 `official-rv.img` 前后 SHA256 同为 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`，`root namespace` 平衡释放（`balanced=true`），观察 `{"exited_zero_unjudged": 62, "failed_exit": 4}`。
- 以匹配 `pre-20250615`（`4b40ee92e8b594fb20e3957ebc2f79ad43aca538`）源码的 `scripts/adjudicate-platform-basic.py` 离线判定输出（`adjudication-abf90a3e`）：
  - `musl`: `28 passed / 4 failed`（失败：`execve` unknown `[1, 221, 221]`、`mount` unknown `[1, 40, 40]`、`times` unknown `[1, 153, 153]`、`umount` unknown `[1, 40, 40]`）
  - `glibc`: `28 passed / 4 failed`（失败：`execve` unknown `[1, 221, 221]`、`mount` unknown `[1, 40, 40]`、`times` unknown `[1, 153, 153]`、`umount` unknown `[1, 40, 40]`）

## 已知限制与后续工作

1. 当前六项原 LTP 仅为第一批探针（`exit01`、`getpid01`、`getppid01`），并非全量 LTP 套件，也不构成正式比赛分数。后续若扩展更多 LTP 用例（如信号/定时器/文件类，包括当前记录到的 `103` `setitimer`、`227`、`278` `getrandom` 回退触发路径）或继续补齐原 `basic` 盘剩余 `execve`/`mount`/`times`/`umount`，需继续以真实日志与反例推进。
2. `kernel/src/user_probe.rs:693` 在 `--features user-probe` 下有一条 pre-existing `unused_mut` 编译警告（本次未修改该文件，如后续触碰 `user_probe.rs` 可顺便清理）。
3. LoongArch 64 用户态、PCI 设备驱动、`CLONE_VM`/线程、完整信号帧递送与回收均未实现；当前 `loongarch64/paging-noexec` 仍保留原有 2 处 QEMU PNX 已知 XFAIL。
4. 本地 Python 回归单测及工作树最终确认见 `tests/regression` 与 [handoff.md](../handoff.md)。
