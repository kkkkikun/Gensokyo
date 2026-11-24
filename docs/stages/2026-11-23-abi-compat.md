# 动态链接、信号掩码与 POSIX 兼容阶段及 LTP 再验证

2026-11-23。接续 `fp-context`（`run.364395ce`）揭露的三类阻塞（`glibc` `ld.so` stat `EINVAL`、`/proc/meminfo` `ENOENT`、`musl exit01` 信号阻塞 `Exited(4)`）与 `run.83675648` 新揭示的 `_Fork`/`clock_gettime`/`prlimit64`/`/tmp` 阻塞，本阶段完成分批实现、中间失败修正、全核心与持久化验证、`make smoke`、6 项 LTP 再探针与原始发布盘对照。设计细则见 [abi-compat 设计](../design/abi-compat.md)。

> 重要纠偏：上一阶段文档将 `run.364395ce` 中 `/musl/ltp/testcases/bin/exit01` 的 `unsupported syscalls count=36 first=135 last=135` 记作 `rt_sigaction=135`。核对 `/usr/include/asm-generic/unistd.h` 后确认 `134 = __NR_rt_sigaction`、`135 = __NR_rt_sigprocmask`；原告警由未实现 `rt_sigprocmask` 触发。

## 源码快照、中间失败与全量验证

所有运行均基于基线 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8` 的 dirty 未提交工作树（未执行 `git commit`/`push`）。固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，容器 8 CPU / 16 GiB / 离线 / 非特权，`nightly-2025-05-20`，QEMU 10.0.2（RV 1 GiB / `smp=1`）。

| 快照 / 归档 SHA256 | 命令与真实结果 |
| --- | --- |
| `run.1gw98bMh` / `de885c3cca0951c0bf69f6b17fea45da78e4faa332bd67c6617cb5b097148e6c`（第一批完成态） | `bash scripts/remote.sh abi-check`：通过 `fmt`、257 项宿主测试、默认/`contest` 双架构 Clippy、`abi-probe`（`children=3 reaped=4`）、`pipe`/`metadata`/`fd`/`fp`/`process` 探针与 `make all`（`Status: 0`）。 |
| `run.83675648` / `49dfc9a89590f85e718070b11d7d8b477c039fc9cd92c3e26ffa58417f36dc7a`（第一批后 LTP 探针） | `remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1`：`/musl/ltp/testcases/bin/exit01` 首次 **`exited=0`**（`unsupported=0`，`exit01 1 TPASS : exit() test PASSED`）；`/glibc` 3 项首次穿过 `ld.so`/`libc.so.6` 装载，但 `glibc/exit01` 停在 `fork(): EINVAL`（`clone 0x01200011`）且 4 个 `getpid01`/`getppid01` 停在 `mkdtemp(/tmp/...): ENOENT`、`261=prlimit64`、`113=clock_gettime`（`Status: 0`，`ltp_pass_count=null`）。 |
| `run.rvgrsda6` / `e837979dce3b2b3e4c48da25c51c4602aa013dff2814b78b8caf4d8d698ec0a6`（保留失败） | 第二批改后首轮 `abi-check` 在 `cargo fmt --check` 失败（`disk_suite.rs:137` 与 `process.rs` 4 处折行差异，exit `1`/`2`）。修复后重跑。 |
| `run.hY2PRtGj` / `331190c53dd3ae5d3df9023403b2f60bf7d3c37907aeebd7b11584870b56cb51`（保留失败） | 格式通过、`257` 宿主与双架构默认 Clippy 通过，但在 `contest` Clippy `kernel/src/process.rs:299` 触发 `-D unused-mut` 错误（`Ok(mut space)`）。移除冗余 `mut` 后重跑。 |
| `run.tuggsBkm` / `f8c94b0c3d436c73e163f6997a4516401617f028f998dd765672fefc60aa28d8`（保留失败） | 编译、257 宿主与双架构 Clippy 均通过，`abi_compat` 全量功能通过、帧 `260939->260939`、`root namespace released` 堆完全平衡，但 `scripts/check-abi-probe.py` 第 25 行在 `writable-root` 下仍按单程序断言 `h1 == h2`（`/tmp` 在持久 `RootState` 内保留了 `128B` `Vec` 容量增量，`heap-audit=namespace-lifetime`）。对齐为 `report-basic-group.py` 一致的 `namespace_heap_verified` + 帧/live 逐程序守恒后通过。 |
| `run.CLVMSN8o` / `6c5f72d77c6e22e68c659012d10689b24eb327622e382ffeab4bf4d64635b1ac` | `bash scripts/remote.sh abi-check`（`Status: 0`）：`fmt --all --check`、257 宿主单测、默认与 `contest` 双架构 Clippy（`-D warnings`）、`abi-probe`（`logs/abi-probe.b4KIxt4w`，`children=4 reaped=5`、`unsupported=0`、5 组新断言、`frames=260939->260939`、`root namespace released` `balanced=true`）、`pipe`/`metadata`/`fd`/`fp`/`process` 五套探针及双架构 `make all` 全通过。 |
| `run.UAh9cp91` / `6c5f72d77c6e22e68c659012d10689b24eb327622e382ffeab4bf4d64635b1ac` | `bash scripts/remote.sh persistent-check`（`Status: 0`）：27 项 Python 回归（`tests/regression`）、257 宿主、默认与 `contest,writable-root` 双架构 Clippy、`persistent-probe`（`logs/persistent-probe.UTKWk5Bm`，验证预建 `/tmp` 未影响跨程序文件/目录生命周期及整段 `RootState` 堆回收）与双架构 `make all` 全通过。 |
| `run.rLFWu9JD` / `6c5f72d77c6e22e68c659012d10689b24eb327622e382ffeab4bf4d64635b1ac` | `bash scripts/remote.sh smoke`（`Status: 0`）：46 项 QEMU 检查通过、2 项已知 `loongarch64/paging-noexec` XFAIL、`release`+`debug` `user-probe`、`trap-nested`、`check-elf.py` 与 `make all` 全通过。 |
| `run.587c3586` / `2c38ca11dea89030b041c1cfaf14f5eea773f84c05397fa6fffebf2a148a75f8` | `scripts/remote-native.ps1 -Task ltp-probe -AssetRun run.adadeec1`（`Status: 0`，`logs/ltp-probe.kKm59nux/`，`subset.img` 前后 SHA `2cc283940faed51b645106f12eea0e5bf6b700b203d1751a6efdca953a5ae503` 不变）：`musl exit01` 与 **`glibc exit01` 均 `exited=0`** 并打印 `TPASS`，4 个 `getpid01`/`getppid01` 越过 `/tmp` 与 `clock_gettime` 到 `tst_tmpdir.c:287 chown(...,-1,-38): ENOSYS`。不计 LTP 平台分数（`ltp_verdict=not_adjudicated`, `ltp_pass_count=null`）。 |
| `run.88259493` / `00ce3241a2fe8b07f9d0d12ace2d2f5d1a8ba92fe787d56df812288d4bc4bc15` | `scripts/remote-native.ps1 -Task platform-probe -AssetRun run.adadeec1`（`Status: 0`，`official-rv.img` SHA `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8` 不变）：66 程序 `58 exited_zero_unjudged / 6 failed_exit / 2 faulted`，整盘 `root namespace released` `balanced=true`。本地 pinned tag `4b40ee92e8b594fb20e3957ebc2f79ad43aca538` `adjudicate-platform-basic.py`（`logs/remote/run.88259493/logs/platform-probe.gVndORFl/adjudication-0b059318/summary.json`）：RV `musl` 与 `glibc` 两组仍各 **`25 passed, 6 failed, 1 faulted`**，零回归。 |

五轮最终运行生成的默认 `contest` 二进制 SHA256 完全一致：
- `kernel-rv`：`b5b8b32f8a03ba5503960557d08b46a71568327a83e3c9fdaa4c74a10d0dd117`
- `kernel-la`：`d30f428273dbf13c812326a2289310b31ba28bb7987e02b2641c8217d51ea303`
- LTP 探针内核 `run.587c3586/logs/ltp-probe.kKm59nux/kernel-rv.probe`：`0e6a19d4f2200d32514c585e6876ce44b7689ad15b10c46fa229eb6d6d008e41`（独立于默认产物）。

## 6 项 LTP 跨三阶段演进对照（非官网全环境）

| 原始 ELF | `run.364395ce`（`fp-context`） | `run.83675648`（第一批后） | `run.587c3586`（第二批后最终） |
| --- | --- | --- | --- |
| `/musl/ltp/testcases/bin/exit01` | `Exited(4)`，`TPASS` 但缺 `rt_sigprocmask=135` 触发 36 次 `TWARN` | **`exited=0`**，`TPASS`，`unsupported=0`，`children=1 reaped=2`，`resumptions=42` | **`exited=0`**，`TPASS`，`unsupported=0`，`children=1 reaped=2`，`resumptions=42` |
| `/musl/ltp/testcases/bin/getpid01` | `Exited(2)`，缺 `/proc/meminfo` | `Exited(2)`，`mkdtemp(/tmp/...): ENOENT`（`unsupported=[1,113,113]`） | `Exited(2)`，过 `/tmp`/`clock_gettime`，停在 `tst_tmpdir.c:287 chown(...,-1,-38): ENOSYS`（`unsupported=[3,176,25]`） |
| `/musl/ltp/testcases/bin/getppid01` | 同上 `Exited(2)` | 同上 `Exited(2)` | 同上 `Exited(2)`（`unsupported=[3,176,25]`） |
| `/glibc/ltp/testcases/bin/exit01` | `Exited(127)`，`ld.so libc.so.6 EINVAL` | `Exited(2)`，过 `ld.so`，`fork(): EINVAL`（`clone 0x01200011`，`unsupported=[4,261,113]`） | **`exited=0`**，`TPASS`，`children=1 reaped=2`，`resumptions=63`，`unsupported=[1,278,278]`（`getrandom` 回退） |
| `/glibc/ltp/testcases/bin/getpid01` | `Exited(127)`，`ld.so libc.so.6 EINVAL` | `Exited(2)`，过 `ld.so`，`mkdtemp(/tmp/...): ENOENT`（`unsupported=[7,261,113]`） | `Exited(2)`，过 `ld.so`/`/tmp`/`clock_gettime`，停在 `tst_tmpdir.c:287 chown(...,-1,-38): ENOSYS`（`unsupported=[3,278,54]`） |
| `/glibc/ltp/testcases/bin/getppid01` | 同上 `Exited(127)` | 同上 `Exited(2)` | 同上 `Exited(2)`（`unsupported=[3,278,54]`） |

## 下一步阻塞与验收条件

1. **`getgid`/`getegid`（`176`/`177`）、`fchownat`（`54`）、`fcntl`（`25`）与 `getrandom`（`278`）**：
   - `getpid01`/`getppid01` 中 `tst_tmpdir.c:287` 因 `getgid` 返回 `-38` 并传入 `chown(..., -1, -38)` 触发 `ENOSYS`；`musl` 清理/目录路径同时需要 `fcntl`（`25`，如 `F_GETFD`/`F_SETFD`/`F_DUPFD`/`F_DUPFD_CLOEXEC`/`F_GETFL`/`F_SETFL`）；`glibc` 会调用 `getrandom`（`278`）。
   - 验收标准：`fchownat` 需严格遵循下层 ext4 只读（`-EROFS`）、空路径/`AT_EMPTY_PATH` 与 RAMFS 元数据所有权边界；重跑 `ltp-probe` 时 `getpid01`/`getppid01` 应不再在 `tst_tmpdir.c:287` 中断，继续暴露 `getpid01`/`getppid01` 本体需求（如 `/proc/sys/kernel/pid_max` 或共享结果区）。
2. **`basic` 剩余 7 项缺口评估**：仍为 `execve`（`221`）、`getppid`（root 父为 0）、`mount`/`umount`（`40`/`39`）、`times`（`153`）、`mmap`/`munmap`（`MAP_SHARED` `-95`）。

## 拟拆分的 Conventional Commit 草案（未暂存/未提交）

```text
feat(syscall,fs,task): unblock glibc dynamic linking, signal masks, clock, prlimit64, and clone TIDs

Implement POSIX/LTP startup and runtime compatibility without weakening
kernel safety boundaries or resource accounting:
- Enable AT_EMPTY_PATH (0x1000) in newfstatat (79) and add ioctl (29,
  -ENOTTY/-EBADF) in file.rs to unblock glibc ld.so library loading.
- Add read-only virtual /proc and /proc/meminfo backed by FramePool totals
  in fs::procfs and user_elf.rs with zero per-lookup heap allocations.
- Add per-task SignalState (rt_sigaction=134, rt_sigprocmask=135, fork
  inheritance, zombie clear, and SIGPIPE -EPIPE/-Signaled) and
  sched_getaffinity (123).
- Add clock_gettime (113) via Timebase::now_timespec_signed, prlimit64 (261)
  exposing real kernel bounds, writable-root /tmp initialization in
  disk_suite.rs, and CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID |
  CLONE_CHILD_SETTID support on separate-mm SYS_clone with atomic TID rollback.

Validation: run.CLVMSN8o (abi-check: fmt, 257 host tests, dual default &
contest Clippy, abi/pipe/metadata/fd/fp/process probes, make all),
run.UAh9cp91 (persistent-check: 27 Python tests, contest+writable-root
Clippy & persistent-probe), run.rLFWu9JD (46+2 smoke, user-probe,
trap-nested), run.587c3586 (6-case ltp-probe: musl & glibc exit01 exited=0
TPASS), run.88259493 + pinned 4b40ee92 adjudicator (unchanged raw basic
disk 25/6/1 per RV group, balanced namespace heap). No CLONE_VM, async
signal delivery, execve, fchownat, LA user/FPU, or platform score claimed.
```
