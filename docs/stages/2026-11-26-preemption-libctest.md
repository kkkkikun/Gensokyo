# 2026-11-26 Phase 2c：双架构时间片抢占、`SYS_MADVISE (233)` 与 `libctest` 官方盘首轮摸底

## 问题与目标

Phase 2b 收口时仍遗留三项重点问题：
1. 协作调度缺少用户态时间片抢占与定时阻塞提前唤醒机制（仅依赖 `sched_yield` 或 `ITIMER_REAL`）。
2. RV64 `/musl/libc-bench` 存在 `158` 次 `233`（`madvise`）未支持系统调用；`/glibc/libc-bench` 在第 6 项后 `180 s` 超时原因尚缺运行态线程精确现场。
3. 尚未接入针对只读官方原盘 `/musl/libctest_testcode.sh`（静态 + 动态）的可复用基线脚本。

## 设计理由与实现入口

详见 [preemption-madvise.md](../design/preemption-madvise.md)，主要代码与脚本改动：
- 双架构时间片抢占与超时线程诊断：[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)（`Family::run` `10 ms` 多就绪线程抢占、`ClockSleeping`/`FutexWaiting`/`Polling` 截止点并入 `publish_alarm`、`report_timeout_threads`）。
- `SYS_MADVISE (233)`：[syscall.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/syscall.rs)、[mm/user.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user.rs)（`UserPage::anonymous` 与 `map_private_zeroed_page`）、[mm/user_vm.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/mm/user_vm.rs)（`madvise_range` 与 `madvise_dontneed_zeroes_private_anon_and_rejects_unmapped` 宿主单测）、[file.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/file.rs)。
- 探针与基线脚本：[tests/user/pthread_clone.c](file:///w:/home/kikun/Competition/core/Gensokyo/tests/user/pthread_clone.c)（新增 `madvise(233)` 正反例与纯用户态无 `sched_yield` 自旋抢占验证）、[scripts/libctest-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/libctest-probe.sh)、[scripts/remote.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/remote.sh)（接入 `libctest-baseline`）。

## 双架构差异

- RV64 通过 SBI `TIME`（`10 MHz`，`10 ms = 100_000` ticks）、LA64 通过核定时器 `CSR_TCFG`（`100 MHz`，`10 ms = 1_000_000` ticks）共同复用 `watchdog::publish_alarm`，纯用户态自旋抢占探针在两架构均正常切换通过。
- `libc-bench` 双架构表现完全对称（`musl` 均 27 项全过且 `unsupported=0`；`glibc` 均输出前 6 项并在 `mmap` 返回点附近超时）。
- `libctest` 首轮因未绑定 `/bin/sh`，RV64 `/musl/busybox ash` 报 `./run-static.sh: not found`，LA64 报 `sh: can't execute './run-static.sh': Exec format error`。

## 验证证据与过程留痕

固定环境：`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`（未提交工作树，空暂存区），容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`Restored vendor inputs: 0`，同一冻结源码归档 **`5ae3a9f71df7204aa2c18c77da26c188623790111498658bc87fa1dc75f974f1`** 五连一次全通过（零中间失败）：

| 远端运行 | 命令 | 状态 | 核心实证结果 |
| --- | --- | --- | --- |
| `run.pfYoNPbA` | `bash scripts/remote.sh pthread-check` | `Status: 0` | `fmt --check`、**327** 宿主单测、双架构默认+`contest` Clippy `-D warnings`、RV64/LA64 `pthread-probe`（含 `madvise` + 纯 CPU 自旋抢占）、`thread`/`proc-stat`/`wait-rusage`/`exec`/`abi`/`msync` 与 `make all` 全过 |
| `run.1Fv8anN3` | `bash scripts/remote.sh contest-check` | `Status: 0` | `make check`、双架构 `contest` Clippy 与 [contest-boot.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/contest-boot.sh) 全过（`CONTEST BOOT OK`） |
| `run.SSfxBlAY` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `Status: 0` | RV64/LA64 全 8 组零回归：Basic 各 **30/32**、LTP 各 **8/8** `113 passed`、BusyBox 四组 **53/53**、Lua 四组 **9/9**、86/86 ELF 帧守恒、根命名空间帧（RV64 `259354`、LA64 `259312`）与 `8 MiB` 根堆 `balanced=true` |
| `run.ETWWRKsn` | `bash scripts/remote.sh libcbench-baseline run.OUXVQt2c` | `Status: 0` | RV64/LA64 `/musl/libc-bench` **27 项全过 `Exited(0)` 且双架构均 `unsupported syscalls count=0`**；`/glibc/libc-bench` 完成前 6 项且 `unsupported=0`，并在超时现场打印出精确 `timeout thread` 寄存器定位 |
| `run.UmP6KdaS` | `bash scripts/remote.sh libctest-baseline run.OUXVQt2c` | `Status: 0` | RV64/LA64 `/musl/busybox sh /musl/libctest_testcode.sh` 均 `exited=0`、0 PANIC/TRAP、帧与根堆回收平衡；暴露出无 shebang 子脚本因未绑定 `/bin/sh` 而未展开执行（RV64 `not found` / LA64 `Exec format error`，`static_starts=0 dynamic_starts=0`） |

默认 `contest` 产物 SHA-256 跨全部五轮运行逐字节一致：
- `kernel-rv`：`4ba43dd5c1bdf9bed6d1a4c9858a9ea49ef5a3bc7b6b1b75b77e6c7236d40bc7`
- `kernel-la`：`eb995053231ff0f8b5487d7031c7e7a3f95d2caa87249ce4f288dc8def7eabc3`

### `libc-bench` 官方原盘结果与超时线程诊断（`run.ETWWRKsn`，180 s 预算）

| 架构与镜像 | 已输出子项 | 结束状态 | 未支持系统调用 | 堆与帧诊断（`contest,syscall-audit-detail`） |
| --- | --- | --- | --- | --- |
| `riscv64` `/musl/libc-bench` | **全 27 项** | **`Exited(0)`** | **`count=0`** | `children=27 reaped=28`, `context resumptions=96346`, `refused heap requests=44`, `heap peak-used=2433200`, `frames=259353->259353 live=0` |
| `loongarch64` `/musl/libc-bench` | **全 27 项** | **`Exited(0)`** | **`count=0`** | `children=27 reaped=28`, `context resumptions=51110`, `refused heap requests=0`, `heap peak-used=2286256`, `frames=259312->259312 live=0` |
| `riscv64` `/glibc/libc-bench` | **6 项**（`b_malloc_sparse`..`b_malloc_big2`） | `TimedOut`（`deadline=1802620178`） | **`count=0`** | `children=7 reaped=8`, `context resumptions=5269`, `refused heap requests=172`, `heap peak-used=2764624`, `frames=259353->259353 live=0`；超时线程：`tid=2 waiting pc=0x2c8b4`, `tid=9 futex pc=0x5a836`, `tid=10 ready pc=0x38bfe sp=0x3000fa10`, `tid=11 ready pc=0x38bfe sp=0x34021ad0` |
| `loongarch64` `/glibc/libc-bench` | **6 项**（`b_malloc_sparse`..`b_malloc_big2`） | `TimedOut`（`deadline=18022468670`） | **`count=0`** | `children=7 reaped=8`, `context resumptions=5487`, `refused heap requests=30`, `heap peak-used=2802528`, `frames=259312->259312 live=0`；超时线程：`tid=2 waiting pc=0x120062f48`, `tid=9 futex pc=0x1200606f4`, `tid=10 ready pc=0x120039fb8 sp=0x3001fb60`, `tid=11 ready pc=0x120039fb8 sp=0x34041ad0` |

本地核验：`python3 -m unittest discover -s tests/regression -v` 29 项全过（`0.611s`）；远端服务器 `runs` 目录下 `>100M` `*.img` 残留数为 `0`；`HEAD = 67a6aff41c8e77cb961b40c731bbc1d44df5802f`，暂存区为空（`CACHED = 0`）。

## 限制与后续（Phase 2d）

1. **`libctest` 原盘入口补充 `/bin/sh` 绑定**：原盘 `/musl/run-static.sh` 与 `/musl/run-dynamic.sh` 均无 `#!` shebang；在 [libctest-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/libctest-probe.sh) 临时启动计划增加 `bind-file-optional /bin/sh /musl/busybox`（或直接在临时计划运行 `sh ./run-static.sh && sh ./run-dynamic.sh` 并对比无 `/bin/sh` 的原行为），即可得到双架构静态/动态 `Pass!`/`FAIL` 完整清单。
2. **`/glibc/libc-bench` `pc=0x38bfe` 根因推进**：结合只读反汇编，glibc `arena.c` 线程堆在 `b_malloc_thread_stress` 尝试 `64 MiB` / `128 MiB` `mmap` 超过 `MAX_MAP_BYTES = 64 MiB` 或引发高频失败循环；Phase 2d 须核对 `new_heap` / `aligned_heap_area` 实际请求大小及惰性按需分页/虚存上限策略。
