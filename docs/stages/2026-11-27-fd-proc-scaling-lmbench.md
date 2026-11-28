# 2026-11-27 Phase 3i 描述符与进程容量扩展及 `lat_ctx` 全档位（2–96）双架构通关

## 问题与目标

Phase 3h 在独立预算下完成了 `lat_ctx` 2–32 进程的双架构四组门禁，但原盘 `lmbench_testcode.sh` 的完整参数为 `lat_ctx -P 1 -s 32 2 4 8 16 24 32 64 96`。现有内核存在三处明确容量上限：

1. `kernel/src/fd.rs` 的 `MAX_FDS = 128` 与 `MAX_OPEN_FILES = 256`：64/96 进程仅数据管道两端就需要 128/192 个描述符（另加 stdio 与控制管道）。
2. `kernel/src/poll.rs` 的 `SelectFds` 固定使用 `u128`（仅支持 128 个 FD）。
3. `kernel/src/task/mod.rs` 的 `MAX_LIVE_PROCESSES = 64`：96 进程加上父进程与 shell 需要至少 98 个并发进程槽位。

本阶段扩展上述三处容量，避免大内联数组膨胀栈帧与空槽堆占用，更新对应单测与用户态容量探针，并在双架构原盘验证完整 2–96 进程 `lat_ctx`。

## 设计与实现

- **堆上 FD 表与容量扩展（`kernel/src/fd.rs`、`kernel/src/file.rs`）**：将 `MAX_FDS` 提升至 `256`、`MAX_OPEN_FILES` 提升至 `512`。将 `fd::Table::slots` 从内联定长数组改为通过 `Table::try_new()` 可失败预留的 `Vec<Option<Descriptor<'a, T>>>`（`Files::initial` 与 `Table::fork_copy` 统一经由 `try_new` 返回 `Error::NoMemory` -> `-ENOMEM`）。`Table` 本身保持 24 字节，避免 `fork_copy` 占用 6 KiB 内核栈，也避免 128 个空 `Process` 槽位预占 ~900 KiB 堆；`Drop` 仍不分配内存。
- **4-word `pselect6` 位图与枚举体积控制（`kernel/src/poll.rs`）**：将 `SelectFds` 泛化为 `const FD_SET_WORDS: usize = gensokyo::fd::MAX_FDS / 64`（当前 4 个 `u64`，覆盖 256 FD），保持 `width = usable.div_ceil(64) * 8` 整字读写语义以完全兼容 128-bit `fd_set` 调用方。首轮 `contest` Clippy 检出 `State::Polling` 触发 `clippy::large_enum_variant`（288 B vs 84 B），随后将 `ReadyFds::Select` 改为 `Box<SelectFds>`（`Box::try_new` 失败返回 `-12`），无需压制 lint 即恢复紧凑 `State` 枚举。
- **进程槽位扩展（`kernel/src/task/mod.rs`、`kernel/src/task/resource.rs`）**：将 `MAX_LIVE_PROCESSES` 提升至 `128`（`RLIMIT_NPROC` 自动反映为 128），`resource.rs` 单测改为引用 `crate::fd::MAX_FDS` 而非硬编码 `128/129`。
- **探针与门禁同步**：更新 `tests/user/nofile.c`（默认 256、上限拒绝 257）、`tests/user/fd.c`（253 次 `dup` 容量）、`tests/user/pipe.c`（252+1 槽位原子 pair 拒绝与复用），并在 `tests/user/proc-stat.c` 新增第 4 ABI word（`fd >= 200`、`nfds = 256`）的 `pselect6` 就绪与关闭 `-EBADF` 校验。`scripts/lmbench-probe.sh` 的 `context` 模式扩展至完整 8 档 `2 4 8 16 24 32 64 96`（组预算 240 s，外层超时 270 s）。

## 本地验证证据

被测源码为 `HEAD = a9d6fca` 加 Phase 3f–3i 未提交工作树（暂存区为空）。环境：Rust `nightly-2025-05-20`，本地 QEMU `9.2.1`（因缺 slirp 使用 `QEMU_CONTEST_DEVICES=0`），单 hart、1 GiB 内存，只读 pre-20250615 原盘。

- **静态检查与单测**：`make check`（`cargo fmt --check`、338 项宿主单测、双架构默认 Clippy）、双架构离线 `contest` Clippy（`-D warnings`）、29 项 Python 脚本回归全部通过。
- **RV64 定向用户探针**：
  - `nofile-probe.sh`：`NOFILE USER PROBE OK`（`logs/nofile-probe.XIyqTweB`）
  - `pipe-probe.sh`：`PIPE USER PROBE OK`（`logs/pipe-probe.9vQ2O4I8`）
  - RV64 `proc-stat`：`PSELECT SETS EOF TIMEOUT AND SIGNAL MASK OK`、`children=37 reaped=38`、`unsupported=0`、`balanced=true`（`logs/proc-stat-rv.GULpHfGH/serial.log`）
  - RV64 `fd`：`PASS: riscv64 file sharing, fd capacity, dup3 replacement, flags, pipe EOF and reclamation`（`logs/fd-probe-rv.rEJO1ac1/serial.log`）
  - 本机缺 LA64 交叉 GCC，LA64 C 探针留待远端 `pthread-check` 补验。
- **双架构 × 双 libc 原盘 `lat_ctx` 2–96 门禁**：
  - 复现命令：`QEMU_CONTEST_DEVICES=0 bash scripts/lmbench-probe.sh <arch> logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-{rv,la}.img context </dev/null`
  - 证据日志：`logs/lmbench-riscv64.MQVNcX7b/{musl,glibc}.serial.log`、`logs/lmbench-loongarch64.lweeTvsA/{musl,glibc}.serial.log`

| 架构与 libc | 2 | 4 | 8 | 16 | 24 | 32 | 64 | 96 | 峰值堆（B） | 最小空闲帧 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| RV64 musl | 129.35 | 160.13 | 204.53 | 318.63 | 400.25 | 501.50 | 880.59 | 1206.07 | 2,527,504 | 234,929 / 257,298 |
| RV64 glibc | 120.13 | 145.13 | 186.77 | 309.27 | 383.41 | 481.36 | 870.34 | 1199.81 | 3,080,592 | 223,348 / 257,298 |
| LA64 musl | 173.91 | 245.61 | 309.65 | 485.21 | 548.93 | 662.88 | 1095.83 | 1682.72 | 3,700,912 | 231,688 / 257,248 |
| LA64 glibc | 169.93 | 183.22 | 260.07 | 411.44 | 562.47 | 624.30 | 1060.70 | 1508.76 | 3,999,552 | 203,510 / 257,248 |

四组合计 32 行测量全部通过，每组 `exited=0`、`children=247 reaped=248`、`unsupported=0`、`live=0`，原盘前后 SHA-256 一致，帧与根堆均 `balanced=true`。

## 完整脚本观测与后续边界

- 本地试跑 RV64 `lmbench-probe.sh riscv64 ... suite`（`logs/lmbench-riscv64.AKhjl9IU`，240 s 预算）在完成前 7 项后超时，串口记录 `Simple stat: 2508.67 µs`、`Simple open/close: 2656.43 µs` 与 `77,705` 次 VirtIO 块请求（同路径 `/var/tmp/lmbench` 位于 RAMFS，但 `Overlay` 查找仍反复访问无缓存的下层 ext4 磁盘；远端 `run.S8NipMjR` 同项为 `783.29 µs`）。
- 下一步高收益方向：
  1. 优化 `Overlay` 路径查找（已由 RAMFS 覆盖的目录/文件短路下层 ext4 查询，或增加轻量只读块缓存），大幅降低 `stat`/`open`/`lat_fs` 延迟以使完整 `lmbench_testcode.sh` 在单次预算内收口；
  2. 排查 `run.S8NipMjR` 中 `lat_proc shell` 出现的 `sh: /tmp/hello: not found`（`cp hello /tmp` 后权限或路径原因）；
  3. 获用户确认远端上传授权后，串行补跑 `pthread-check`、`lmbench-context run.OUXVQt2c`、`lmbench-focused run.OUXVQt2c`、`lmbench-baseline run.OUXVQt2c` 与 `default-entry-check run.OUXVQt2c`。
- 本轮未执行远端任务，未执行 `git add`、`git commit` 或 `git push`。
