# 2026-11-27 Phase 3a 启动期帧后端 RAMFS 配额与 `iozone` 原盘基线

以 `67a6aff` 和 Phase 2k 未提交工作树为基础，进入 Phase 3，先对只读官方原盘 `iozone` 的前两条真实命令（自动测量 `-a -r 1k -s 4m` 与四进程吞吐 `-t 4 -i 0 -i 1 -r 1k -s 1m`）建立双架构、双 libc 观测入口并消除首个文件系统配额阻塞。

## 问题与设计

- **首轮原盘定位**（本地 RV64 隔离目录 `logs/phase3-iozone.sagun0p1/`）：
  - `serial.log`：初版临时计划未绑定 musl 加载器路径，`/musl/iozone` 报 `rejected=interpreter path lookup failed`。
  - `serial-retry.log`：补齐加载器绑定后，`/musl/iozone -a -r 1k -s 4m` 在写入第 128 个 `1 KiB` 块时触发既有 `Limits::default()` 单文件 `128 KiB` 上限，报 `Error writing block 128, fd= 3` / `write: File too large` 并 `Exited(74)`；四进程吞吐 `/musl/iozone -t 4 -i 0 -i 1 -r 1k -s 1m` 独立停在未实现的 `shmget(194)`，报 `Unable to get shared memory segment(shmget)`、`Error 38` 并 `Exited(119)`。
- **配额分层设计**：在 [overlay.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/overlay.rs) 的 `RootState::new` 中区分载荷后端：仅当 `PageSource::Frames(..)`（启动期 `FramePool` 支撑的 RAMFS）时，将总量配额提升为 `8 MiB`（`data_capacity`）、单文件上限提升为 `4 MiB`（`file_bytes`），`nodes` 保持 `256`；堆后端夹具（`PageSource::Heap`）保持 `Limits::default()`（`512 KiB` / `128 KiB`），不占用固定内核堆预算。
- **实现与探针入口**：
  - [overlay.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/overlay.rs)：`RootState::new` 按 `PageSource` 分流配额。
  - [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh)：新增 `test_boot_file_quota`（`BOOT RAMFS FOUR MIB AND AGGREGATE QUOTA OK`），覆盖 `4 MiB` 单文件分配与末字节写入、超单文件返回 `-27 EFBIG`、第二文件占满 `8 MiB` 总量、第三文件写返回 `-28 ENOSPC`、截断释放后容量可复用及删除回收。
  - [iozone-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/iozone-probe.sh) 与 [remote.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/remote.sh)：新增 `iozone-baseline` 远端任务，复用 `run.OUXVQt2c` 只读原盘并核对前后磁盘 SHA-256。

## 已执行验证

- **本地检查**（`logs/phase3-local.log`）：`make check` 通过（`337 passed; 0 failed` 宿主单测、双架构默认 Clippy `-D warnings`）。
- **本地 RV64 原盘对照**（`logs/phase3-iozone.sagun0p1/`）：修前 `serial-retry.log` 报 `Exited(74)`；修后 `serial-fixed.log`（内核摘要 `1d64691cf0e0dbecee75863b82ba6f2f8afe62f115ee5bbf667f7167388ac432`）的 `/musl/iozone -a -r 1k -s 4m` 输出完整 `4096 1` 性能结果行并 `exited=0`，四进程吞吐仍在 `shmget(194)` 退出 `Exited(119)`。

## 冻结归档

远端容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，原盘复用 `run.OUXVQt2c` 压缩资产，guest `1 GiB`、单核、只读。三轮串行运行共享同一未提交源码归档 SHA-256：`278cdfd40db6203821fdf908acd039628b30deeb8e13ec1ed3c325428869523d`。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.h53mg719` | `bash scripts/remote.sh pthread-check` | `Status: 0`，337 项宿主单测、双架构 Clippy、`BOOT RAMFS FOUR MIB AND AGGREGATE QUOTA OK` 及全部核心探针通过 |
| `run.BEDrUAeQ` | `bash scripts/remote.sh iozone-baseline run.OUXVQt2c` | `Status: 0`，双架构只读原盘哈希一致、帧与根堆均 `balanced=true`；具体四组观测见下表 |
| `run.x9c7sMYd` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0`，双架构各 8 组默认入口（Basic/LTP/BusyBox/Lua）与资源回收全部通过 |

三轮恢复的默认内核逐字节一致：
- `kernel-rv`：`13034f2efb4e4c2b451447c8dd2615c41a2f9241fb75360f05615dd1e5265104`
- `kernel-la`：`0bfa3487b679d12440efb76755d5a55a6310c16152973a1f6a57da1c425f93f2`

### `run.BEDrUAeQ` 原盘 `iozone` 四组实测明细

串口位于 `logs/remote/run.BEDrUAeQ/logs/iozone-riscv64.NX9aUbzR/` 与 `logs/remote/run.BEDrUAeQ/logs/iozone-loongarch64.GayUr2fv/`：

| 组合 | `iozone -a -r 1k -s 4m` | `iozone -t 4 -i 0 -i 1 -r 1k -s 1m` | 关键观测 |
| --- | --- | --- | --- |
| RV64 / musl | `exited=0`（完整 `4096 1` 结果行） | `Exited(119)` | auto `unsupported=[81, 81]`（`sync`）；throughput `unsupported=[194]`（`shmget`） |
| RV64 / glibc | `exited=0`（完整 `4096 1` 结果行） | `Exited(119)` | auto `unsupported=[81, 81]`（`sync`）；throughput `unsupported=[194]`（`shmget`） |
| LA64 / musl | `exited=0`（完整 `4096 1` 结果行） | `Exited(119)` | auto `unsupported=[81, 81]`（`sync`）；throughput `unsupported=[194]`（`shmget`） |
| LA64 / glibc | `Exited(127)` | `Exited(127)` | `unsupported=0`；动态链接器报 `libc.so.6: cannot open shared object file` |

## 已知限制与下一步

1. **LA64 glibc 动态库路径**：`scripts/iozone-probe.sh` 仅写入 `bind /lib /glibc/lib` 与 `bind-optional /lib64 /glibc/lib`，未像 `config/boot-plan-la.conf` 的 `ltp-glibc` 那样提供 `LD_LIBRARY_PATH=/glibc/lib`（或核对 LA64 glibc `iozone` 实际搜索路径），导致 LA64 glibc 两组尚未进入 `main`。
2. **SysV 共享内存与 `sync`**：四进程吞吐入口需要 `shmget(194)` / `shmctl(195)` / `shmat(196)` / `shmdt(197)`；自动测量期间另调用了 2 次 `sync(81)`。
3. 本阶段结果为项目离线原盘观测，不替代比赛平台得分；尚未将 `iozone` 接入默认 `config/boot-plan*.conf`，亦未执行 Git 暂存、提交或推送。
