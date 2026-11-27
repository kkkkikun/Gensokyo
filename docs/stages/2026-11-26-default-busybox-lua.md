# 2026-11-26 `free` 数值修复与双架构默认入口集成（BusyBox/Lua）

## 问题与目标

1. **修复 `free` 数值偏差**：`run.wdQm3pvG` 验证脚本仅检查命令退出码，但逐行核对串口显示 `musl BusyBox` `free` 输出 `Mem: 0 0 0 0 0 1042116`，`glibc BusyBox` 更打印未初始化栈垃圾（`used=18014398509395392`、`Swap: 242284416 4079328 238205088`）。根因在于 `SYS_SYSINFO`（`179`）此前返回 `-ENOSYS (-38)`，BusyBox `free` 未检查失败并直接读取未清零的 `struct sysinfo` 栈空间，同时 `/proc/meminfo` 只在 `ReadOnlyProc::new` 构造时采样一次。
2. **接入双架构默认比赛入口**：将 `busybox-musl`、`busybox-glibc`、`lua-musl`、`lua-glibc` 接入 [boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf) 与 [boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf)，保留既有 `basic-{musl,glibc}` 与 `ltp-{musl,glibc}` 次序，隔离两种 libc 的 `/bin`、`/bin/ls`、`/busybox` 绑定，并隔离 `dmesg` 日志重放，避免污染串口测试协议标记。

## 设计与不变量

| 机制 | 实现入口 | 关键不变量与边界 |
| --- | --- | --- |
| Linux LP64 `sysinfo(179)` | [sysinfo.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/sysinfo.rs)、[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs) | 固定 `SIZE = 112`（`uptime@0`、`totalram@32`、`freeram@40`、`procs u16@80`、`mem_unit=1 u32@104`，其余填零）。`totalram` 与 `freeram` 来自同一 `FramePool` 的 `total_frames()`/`free_frames()`；先 `check_writable` 再 `copy_to_user`（错误返回 `-14 EFAULT`）。`Family` 非活跃根采样；无 swap/shmem/buffer cache/高mem/loadavg，保持 `0`。 |
| `/proc/meminfo` 实时刷新 | [procfs.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/fs/procfs.rs)、[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)、[user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs) | `MemInfo::from_pool(pool)` 与 `Family::refresh_proc` 在每次系统调用前刷新 `MemTotal`/`MemFree`/`MemAvailable`，保证 `/proc/meminfo` 与 `sysinfo(179)` 口径一致；无固定小缓冲截断，不增动态堆分配。 |
| 组作用域只读绑定 | [boot_plan.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/boot_plan.rs)、[disk_suite.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_suite.rs)、[boot-plan.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan.conf)、[boot-plan-la.conf](file:///w:/home/kikun/Competition/core/Gensokyo/config/boot-plan-la.conf) | 新增 `bind-group` 与 `bind-group-file`（要求已声明组、禁止覆盖全局路径、全局+单组共享 `MAX_BINDINGS = 8` 预算；最大组数 `MAX_GROUPS = 8` 精确容纳 `basic×2 + ltp×2 + busybox×2 + lua×2`）。默认入口保留 `Basic` 与 `LTP`，仅当 `group-command` 可执行体存在时进入对应 `ReadOnlyNamespace` 绑定；最小测试盘缺少 `/musl/busybox` 等程序时安全跳过，不影响 `contest-boot.sh`。 |
| `dmesg` 与协议流隔离 | [console.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/console.rs)、[disk_suite.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_suite.rs) | 内核 `printk` 环为每行添加 `kernel: ` 前缀，满环读取时跳过被截断首行以防伪造 UART 协议行；`#### OS COMP TEST GROUP START/END`、`RUN LTP CASE`、`FAIL LTP CASE` 改走 `console::protocol`（`record: false`），确保后续 `dmesg` 不会重放组协议或统计计数行。 |
| 探针与默认全盘检查 | [msync.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/msync.c)、[msync-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/msync-probe.sh)、[check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py)、[default-entry-check.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/default-entry-check.sh)、[remote.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/remote.sh) | `msync` 双架构裸 syscall 探针覆盖 `179` ABI、-14 错误页、2 页 RAMFS 文件分配与回收后的 `freeram` 精确对账、以及 `fork` 子进程 `procs=2` 计数。`default-entry-check` 复用 `run.OUXVQt2c` 压缩原盘硬链接，按架构单次解压、退出即清理，校验完整 8 组单次启动与真实数值。 |

## 双架构差异

- **RISC-V 64**：全局绑定 2 条（`/lib -> /glibc/lib`、`/lib/ld-musl-riscv64.so.1 -> /musl/lib/libc.so`），BusyBox/Lua 组绑定 3 条，单组峰值 5 条；8 组共 86 次 ELF 执行，根命名空间空闲帧 `260893->260893 balanced=true`。
- **LoongArch 64**：全局绑定 3 条（增加 `/lib64 -> /glibc/lib` 与 `ld-musl-loongarch-lp64d.so.1`），BusyBox/Lua 组绑定 3 条，单组峰值 6 条（`< MAX_BINDINGS = 8`）；8 组共 86 次 ELF 执行，根命名空间空闲帧 `260852->260852 balanced=true`。

## 验证证据与过程留痕

固定环境：`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`（未提交工作树，空暂存区），容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`rustc 1.89.0-nightly (60dabef95 2025-05-19)`、`qemu-system-{riscv64,loongarch64} 10.0.2`，guest `MEMORY=1G`、`QEMU_SMP=1`、`QEMU_DISK_READONLY=1`，`Restored vendor inputs: 0`。

### 中间失败留痕

1. **`run.79Y2uWtj`（`msync-check`，Status 1）**：Codex 额度中断留下的 `kernel/src/boot_plan.rs` 余留断行经本轮修复语法后，首轮远端 `cargo fmt --all --check` 报 4 处折行格式差异，按 `rustfmt` 对齐后即通过。
2. **`run.Jjd9V3W6`（`default-entry-check run.OUXVQt2c`，归档 `882d0e745c7ea58bb28949ae5fc1e1765128f84684890497e6fb1debee4cc160`，Status 1）**：双架构默认内核自身均以 `QEMU=0` 正常关机且原盘 SHA-256 不变，但新写的 [check-default-entry.py](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/check-default-entry.py) 误断言 `/musl/basic/mount` 必须 `exited=0`（单盘无 `/dev/vda2`，实测 `Exited(-100)`），且误以为 `busybox-*`/`lua-*` 的 `disk suite begin:` 处于 `#### OS COMP TEST GROUP START .. END` 内部（实际在 `boot command:` 外层包裹用户态脚本标记）。修正检查脚本并在 `run.Jjd9V3W6` 原始串口日志离线验证后，仅重跑 `default-entry-check`。

### 最终串行通过汇总

- **`run.RFIgoKBe`（`msync-check`，归档 `882d0e745c7ea58bb28949ae5fc1e1765128f84684890497e6fb1debee4cc160`，Status 0）**：`fmt --check`、`318` 项宿主单测（新增 `sysinfo::tests::lp64_offsets_units_and_zero_padding` 与 `boot_plan::tests::group_bindings_are_isolated_and_count_global_entries`）、默认/contest 双架构 Clippy `-D warnings`、双架构 `msync-probe.sh`（输出 `SYSINFO ABI AND FRAME ACCOUNTING OK` 与 `MSYNC RANGE AND SHARED DATA OK`）、`shared-probe.sh` 及 `make all` 全过。
- **`run.2LvJUUjp`（`contest-check`，同归档 `882d0e74...`，Status 0）**：`make check`、双架构 `contest` Clippy 与 [contest-boot.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/contest-boot.sh)（8 组默认配置在最小 Basic 夹具盘严格只跑 `groups-run=2` 并通过原 `official-check.py`，空盘 `groups-run=0`，无盘安全关机）。
- **`run.IupYd0hi`（`default-entry-check run.OUXVQt2c`，归档 `d26073f1fb816194298b73322fc53f6e943a6135c623e85fdfc37f7d0393455b`，仅修改 `check-default-entry.py`，Status 0）**：双架构跨全部四轮（`RFIgoKBe` / `2LvJUUjp` / `Jjd9V3W6` / `IupYd0hi`）默认产物 SHA-256 逐字节一致：
  - `kernel-rv`：`7566541784b13787558174df7809c4e2582a29f8ccb14424e1a0585293f36263`
  - `kernel-la`：`00d7f771dcea4442fc0e051db6fbe1f6caad0edc454e7236378ed52003d02136`
  - 只读原盘 SHA-256 前后不变：RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`、LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`。

| 架构 | 分组（按顺序） | 实测结果与核对证据 |
| --- | --- | --- |
| `riscv64` | `basic-musl` / `basic-glibc` | 32+1 程序全执行；`official-check.py` 离线裁定各 **30/32**（仅缺 `/dev/vda2` 的 `mount` `Exited(-100)` 与 `umount` 失败），`unsupported = [0, 0, 0]` |
| `riscv64` | `ltp-musl` / `ltp-glibc` | 各 **8/8** `exited=0`、`FAIL LTP CASE ... : 0`、**`unsupported = [0, 0, 0]`**；6 个 `Summary:` 合计各 **`passed = 113, failed = 0, broken = 0`** |
| `riscv64` | `busybox-musl` | **53/53**；`Mem: 1045660 total, 6524 used, 1039136 free, 0 shared, 0 buff/cache, 1039132 available`、`Swap: 0 0 0`；`df` `/dev/vda 4194304 3251184 0 100% /`；`hwclock` `2026-11-26`；`which ls` `/bin/ls`；`dmesg` 176 行 `kernel: `、`unsupported = [4, 71, 71]` |
| `riscv64` | `busybox-glibc` | **53/53**；`Mem: 1045660 total, 8020 used, 1037640 free, 0 shared, 0 buff/cache, 1037640 available`、`Swap: 0 0 0`；`df` 同上；`hwclock` `2026-11-26`；`which ls` `/bin/ls`；`dmesg` 178 行 `kernel: `、`unsupported = [64, 78, 78]` |
| `riscv64` | `lua-musl` / `lua-glibc` | 各 **9/9**；`lua-musl` `unsupported = [0, 0, 0]`、`lua-glibc` `[21, 78, 78]` |
| `riscv64` | 全局退出与回收 | `86/86` ELF 帧守恒、`live = 0`；`groups-run=8`；根命名空间帧 `260893->260893 balanced=true`、堆 `balanced=true`；0 PANIC/TRAP |
| `loongarch64` | `basic-musl` / `basic-glibc` | 32+1 程序全执行；`official-check.py` 离线裁定各 **30/32**（仅 `mount`/`umount` 缺 `/dev/vda2`），`unsupported = [0, 0, 0]` |
| `loongarch64` | `ltp-musl` / `ltp-glibc` | 各 **8/8** `exited=0`、`FAIL LTP CASE ... : 0`、`unsupported = [0, 0, 0]`；6 个 `Summary:` 合计各 **`passed = 113, failed = 0, broken = 0`** |
| `loongarch64` | `busybox-musl` | **53/53**；`Mem: 1045540 total, 8732 used, 1036808 free, 0 shared, 0 buff/cache, 1036792 available`、`Swap: 0 0 0`；`df` `/dev/vda 4194304 3508836 0 100% /`；`hwclock` `2026-11-26`；`which ls` `/bin/ls`；`dmesg` 176 行 `kernel: `、`unsupported = [4, 71, 71]` |
| `loongarch64` | `busybox-glibc` | **53/53**；`Mem: 1045540 total, 12780 used, 1032760 free, 0 shared, 0 buff/cache, 1032760 available`、`Swap: 0 0 0`；`df` 同上；`hwclock` `2026-11-26`；`which ls` `/bin/ls`；`dmesg` 177 行 `kernel: `、`unsupported = [65, 78, 78]` |
| `loongarch64` | `lua-musl` / `lua-glibc` | 各 **9/9**；`lua-musl` `unsupported = [0, 0, 0]`、`lua-glibc` `[21, 78, 78]` |
| `loongarch64` | 全局退出与回收 | `86/86` ELF 帧守恒、`live = 0`；`groups-run=8`；根命名空间帧 `260852->260852 balanced=true`、堆 `balanced=true`；0 PANIC/TRAP |

证据索引：`logs/remote/run.IupYd0hi/logs/default-entry.NPFy08Wh/`（`riscv64.{serial.log,summary.json}`、`loongarch64.{serial.log,summary.json}`）、`logs/remote/run.RFIgoKBe/`、`logs/remote/run.2LvJUUjp/`、`logs/handoff-2026-11-26-default-busybox-lua.json`。本地脚本回归 `python3 -m unittest discover -s tests/regression -v` 29 项通过。

## 限制与后续

- 本轮证实在离线 Docker 环境复用官网基准盘得出，**不等于线上评测平台已提交或确认最终分数**。
- `basic` 仅缺单盘不存在 `/dev/vda2` 引起的 `mount`/`umount`；`busybox-glibc` 仍保留 64/65 次非阻断 `unsupported` 日志（包含 `prctl`/`78` 或类似 glibc/ash 探测）。
- 本阶段全部工作仍为未提交增量（`HEAD = 67a6aff`、暂存区为空）；下一阶段可在用户审阅后按功能边界拆分提交，或转向 Phase 2（线程模型 / `libcbench` / `libctest` / 扩展 `LTP`）。
