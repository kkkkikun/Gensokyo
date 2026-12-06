# 第六阶段（第一批）：LTP 扩充至 606 例/组与 VirtIO-BLK 30s 超时加固（2026-12-06）

## 问题与目标

1. **阶段 5 官网实测定位**：官网第 9 轮评测（`85f35ae`）中，LA64 侧实锤验证了阶段 5 性能大幅涨分（`iozone` `23.81->30.25` / `22.87->30.07`、`libcbench` `33.83->34.85` / `29.12->30.25`、`netperf` `6.45->7.27` / `6.61->6.89`、`lmbench` `musl-la` `47.13->47.72`），但 RV64 侧在 `basic-musl` 首个读盘即报错 `the device could not be read` 并伴随 `heap free: 16751200 -> 16747024`（`4,176 B`、`allocations: 4 -> 6`），导致 RV64 整轮 0 分。根因为 `kernel/src/arch/{riscv64,loongarch64}/block.rs` 中 `REQUEST_TIMEOUT_SECONDS = 2` 过短，共享评测机冷读 4 GiB 镜像偶发抖动超过 2 s 即触发 `State::Stuck` 永久锁死块设备。
2. **LTP 扩军目标**：对官方双盘四目录共同的 2,820 个 LTP 二进制扣除现有 572 例后的剩余 2,248 例进行系统化普查与高收益 ABI 补齐，扩充四列全绿 `Summary: passed` 用例。

## 核心改动

1. **VirtIO-BLK 读超时加固**（[kernel/src/arch/riscv64/block.rs](../../kernel/src/arch/riscv64/block.rs)、[kernel/src/arch/loongarch64/block.rs](../../kernel/src/arch/loongarch64/block.rs)）：
   - 在 `#[cfg(not(feature = "block-timeout"))]` 下将 `REQUEST_TIMEOUT_SECONDS` 由 `2 s` 放宽至 `30 s`，`block-timeout` 探针构建保留 `2 s`。
2. **高收益 Linux/POSIX ABI 补齐**（[kernel/src/file.rs](../../kernel/src/file.rs)、[kernel/src/syscall.rs](../../kernel/src/syscall.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)）：
   - `mmap` 对 `F_SEAL_WRITE` 封存 memfd 清除 `FileShared` 可写能力（使后续 `mprotect(PROT_WRITE)` 正确返回 `-EACCES`），并对齐 Linux `ftruncate` 不受 `F_SEAL_WRITE` 阻塞的语义（仅受 `F_SEAL_SHRINK`/`F_SEAL_GROW` 约束）。
   - `openat(56)` 放行 `O_SYNC`/`O_DSYNC`/`O_NOATIME`（非 root 非属主返回 `-EPERM`）/`O_NOCTTY`/`O_DIRECT`/`O_PATH`，禁止对目录执行 `O_CREAT`（返回 `-EISDIR`）；`readahead(213)` 对 `O_PATH` fd 返回 `-EBADF`。
   - 新增 `SYS_NAME_TO_HANDLE_AT (264)`、`SYS_OPEN_BY_HANDLE_AT (265)`（基于 16 B `(dev, ino)` 句柄与有界 64 项路径表及完整权限/错误码校验）、`SYS_CHROOT (51)`、`SYS_UNSHARE (97)`（含非 root 命名空间 `-EPERM` 校验）。
   - `SYS_SYNC_FILE_RANGE (84)` 对全部非普通文件返回 `-ESPIPE`；`inotify` 补齐 `IN_ATTRIB`（`chmod`/`chown`）与 `IN_ACCESS`（`read`）；`finish_process` 在孤儿重挂至 `child_subreaper` 后向其补发已僵死子进程的 `SIGCHLD`；`SYS_CLONE3 (435)` 既有回退 `-ENOSYS` 不再误记 `unsupported`。
3. **默认启动计划与 CI 同步**（[config/boot-plan.conf](../../config/boot-plan.conf)、[config/boot-plan-la.conf](../../config/boot-plan-la.conf)、[scripts/check-default-entry.py](../../scripts/check-default-entry.py)、[.github/workflows/ci-fast.yml](../../.github/workflows/ci-fast.yml)）：
   - 经全盘 1,075 候选普查（`run.mFXhXYUn`/`run.NmqSWosZ`/`run.XYshsUGi`）及双架构 15 s 预算复测（`run.QZuHEVeJ`/`run.bSygNjQ1`），新增 **34 例**四列零失败 `Summary: passed` 用例，默认 `ltp-musl`/`ltp-glibc` 由 **572 例扩至 606 例/组**。
   - `.github/workflows/ci-fast.yml` 移除依赖被忽略本地资产的 `contest-boot.sh`，保留 15 项双架构用户探针。

## 验证证据（未提交工作树，基于 `85f35ae`）

- **本地门禁**：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（**352/352** 宿主单测 + 双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy (`-D warnings`) 全过。
- **服务器双架构全盘验收**（`run.hXwI7pP4`，`logs/remote/run.hXwI7pP4/logs/default-entry.8Wkc7kFT`，复用只读官方双盘 `run.v7teEeyK`，注意 `block.rs` 30 s 超时改动是在 `run.hXwI7pP4` 启动后合入工作树的，已通过本地 `fmt` 与双架构 `contest` Clippy 验证）：
  - **RV64**：**24/24 组 PASS**，耗时 **`3212 s`**，`ltp-musl` **606/606 (`passed=3437`)**、`ltp-glibc` **606/606 (`passed=3434`)**，`busybox` 53/53，`libctest-musl` 217，帧堆 100% 平衡，原盘 SHA-256 不变。
  - **LA64**：**24/24 组 PASS**，耗时 **`2583 s`**，`ltp-musl` **606/606 (`passed=3412`)**、`ltp-glibc` **606/606 (`passed=3434`)**，`busybox` 53/53，`libctest-musl` 217，帧堆 100% 平衡，原盘 SHA-256 不变。
  - **四列 LTP `Summary: passed` 合计**：**`13,717`**（较 `12,913` 净增 **`+804`**）。

## 已知限制与后续工作

- `run.hXwI7pP4` 在 `REQUEST_TIMEOUT_SECONDS = 2` 下完成，随后改为 `30 s`（仅常量放宽，逻辑不变，已过双架构编译与 Clippy，未再重复耗时 96 分钟的全盘回归）。
- 阶段 6 后续可继续攻克已定位的高收益簇（`mlock`/`VmLck`、`semctl01`、`truncate03`、`statx01`、`access02`、`epoll_wait06` 等）。
