# 2026-11-27 Phase 3b SysV 共享内存、`sync` 与全量 `iozone` 双架构通关

本阶段实测范围为自动段和首个四进程吞吐段，覆盖双架构、双 libc 四组。原盘脚本八段由后续 Phase 3o 单独验证。[完整脚本阶段记录](2026-11-27-phase3o-iozone-suite.md)

以本地里程碑提交 `ed1c7eb` 为基线，解决 Phase 3a（`run.BEDrUAeQ`）留下的全部三项 `iozone` 缺口：
1. **LA64 `glibc` 动态库路径**：通过只读检查原盘 `ld-linux-loongarch-lp64d.so.1` 默认搜索路径确认其仅搜索 `/usr/lib64/`；在 [iozone-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/iozone-probe.sh) 补齐 `bind-optional /usr /glibc` 与 `bind-optional /usr/lib64 /glibc/lib`（并将四进程吞吐预算调整至 `120 s`）。
2. **SysV 共享内存与 `sync`**：新增 [shm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/shm.rs)，在 [user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs) 与 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) 接入 `sync(81)`、`shmget(194)`、`shmctl(195)`、`shmat(196)`、`shmdt(197)`。[设计](../design/sysv-shm.md)
3. **双架构定向探针**：在 [proc-stat.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/proc-stat.c) 与 [proc-stat-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/proc-stat-probe.sh) 新增 `test_sysv_shm_and_sync`（`SYSV SHM SYNC FORK STAT RMID AND REAP OK`），覆盖 `sync`、零大小与缺失 key 错误、`IPC_CREAT`/`IPC_EXCL`/`EEXIST`、跨 `fork` 双向读写、`IPC_STAT` 大小与 `nattch` 校验、`SHM_RDONLY`、`IPC_RMID` 延迟回收与重复 `shmdt` 返回 `-EINVAL`。

## 已执行验证

- **本地检查**（`logs/phase3b-local.log`）：`cargo +nightly-2025-05-20 fmt --all --check`、`make check`（`338 passed; 0 failed` 宿主单测、双架构默认 Clippy `-D warnings`）、双架构 `contest` Clippy `-D warnings` 与 `tests/regression` 29 项脚本回归全部通过。

## 冻结归档

远端容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，原盘复用 `run.OUXVQt2c` 压缩资产，guest `1 GiB`、单核、只读。三轮严格串行运行共享同一未提交源码归档 SHA-256：`4e0f7ccc52cb2884f87fd98515bf77cfc7655d98dd5f5e0298e009ccd1e94cf6`（基于 `ed1c7eb`）。

| 运行 | 命令 | 结果 |
| --- | --- | --- |
| `run.tz6sCZzr` | `bash scripts/remote.sh pthread-check` | `Status: 0`，338 项宿主单测、双架构 Clippy、`SYSV SHM SYNC FORK STAT RMID AND REAP OK` 及全部核心探针通过 |
| `run.DwN40SJa` | `bash scripts/remote.sh iozone-baseline run.OUXVQt2c` | `Status: 0`，双架构 × 双 libc 四组共 8 条命令全部 `exited=0`、`unsupported=0`、原盘哈希一致且帧/根堆平衡 |
| `run.ackrfICY` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0`，双架构各 8 组默认入口与资源回收全部通过 |

三轮恢复的默认内核逐字节一致：
- `kernel-rv`：`24ab67b84591d00ee14ff0b7a65d474ec53f5840f6c16090bf4f153397559c9b`
- `kernel-la`：`fac27c198c91dc578fd4b15ae03c004e2ba07e32812a0601c60dc38259f7f08a`

### `run.DwN40SJa` 原盘 `iozone` 四组实测明细

串口位于 `logs/remote/run.DwN40SJa/logs/iozone-riscv64.Hj7wZhDm/` 与 `logs/remote/run.DwN40SJa/logs/iozone-loongarch64.EqbE5uca/`：

| 组合 | `iozone -a -r 1k -s 4m` | `iozone -t 4 -i 0 -i 1 -r 1k -s 1m`（4 进程吞吐） | `unsupported` / 资源回收 |
| --- | --- | --- | --- |
| RV64 / musl | `exited=0`（完整 `4096 1` 行） | `exited=0`（write `419.67` / rewrite `443.04` / read `461.38` kB/s） | `0` / 帧与根堆均 `balanced=true` |
| RV64 / glibc | `exited=0`（完整 `4096 1` 行） | `exited=0`（write `474.09` / rewrite `489.22` / read `440.70` kB/s） | `0` / 帧与根堆均 `balanced=true` |
| LA64 / musl | `exited=0`（完整 `4096 1` 行） | `exited=0`（write `375.95` / rewrite `382.97` / read `392.94` kB/s） | `0` / 帧与根堆均 `balanced=true` |
| LA64 / glibc | `exited=0`（完整 `4096 1` 行） | `exited=0`（write `382.26` / rewrite `352.80` / read `455.27` kB/s） | `0` / 帧与根堆均 `balanced=true` |

## 已知限制与后续工作

- SysV 共享内存作用域限于单 `Family`，不含跨族 IPC 命名空间及 `SHM_HUGETLB`/`SHM_LOCK`。
- 本阶段结果为项目离线原盘观测，不替代比赛平台得分；尚未将 `iozone` 接入默认 `config/boot-plan*.conf`，亦未提交 Phase 3b 改动。
- 下一轮可推进原盘 `lmbench` / `cyclictest` 基线摸底，或扩充更多 `Summary: passed` LTP 测例至默认入口。
