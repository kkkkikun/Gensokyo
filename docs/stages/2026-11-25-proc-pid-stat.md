# 2026-11-25 真实 `/proc/<pid>/stat` 与 wait401

本轮承接 [wait4 资源统计](2026-11-24-wait4-rusage.md) 的同六原始 ELF，先固定 wait401 的真实 `/proc/<ppid>/stat` 缺口。上一运行 `run.6LmHO4kh` 的两 wait401 均已成功 wait4 回收，但子任务因此路径 ENOENT 退出2，整例 Exited(3)。两 wait402 正常，两 wait403 在 tainted 读取失败，记录继续保留。

## 状态来源

[LTP 20240524 tst_process_state.c](https://github.com/linux-test-project/ltp/blob/20240524/lib/tst_process_state.c) 的 `tst_process_state_wait` 打开 `/proc/<pid>/stat`，扫描右括号后的状态字段，等父进程真正进入 S。参考 SHA `19d44c0c163b96ae32b6498309a213e0a0de4c364f5d99067aef05b677bc2c1f`。前六字段按 [Linux v6.12 fs/proc/array.c](https://github.com/torvalds/linux/blob/v6.12/fs/proc/array.c) 核对，参照 SHA `23fa35a9e22158c2bee2bf183c748b82438e4919571eac9c04a4028d24764549`。用例行为以原 ELF 运行证据为准，未复制上游内核实现。

[设计](../design/proc-pid-stat.md)记录从真实 Family 状态和 TaskTable 身份刷新只读快照、comm fork/exec、PID incarnation、目录项和 stale fd 拒绝。不会用固定 S 驱动上游测试，暂不实现其余 Linux stat 字段、`/proc/sys/kernel/tainted` 或原盘分区变动。

## 服务器验收

使用固定学校镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，离线非特权、8CPU/16GiB、nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。既有 WSL 入口严格串行执行 `proc-stat-check`、`ltp-la-wait4 run.RDUEbjw6` 和 `ltp-la-core run.RDUEbjw6`。


定向 `run.R9IMjipP`（dirty 归档 `ff080f65dd82ceaaac59ac6901d264b907d2434f9ea6b182cfcabff720f34dd5`）任务/取回均0。296 宿主、默认及 contest 双架构 Clippy、双架构 proc-stat 探针、wait4 资源统计、exec 和现有 proc/meminfo/ABI 回归、双架构默认构建全部通过。本机额外 29 项 Python 回归通过。

`logs/proc-stat.y6kv5UTf/{riscv64,loongarch64}/serial.log` 中两个探针均实际读取自身 R、pipe 阻塞子 S、wait4 阻塞父 S、回收前 Z，回收后旧 FD 的 pread 明确 ENOENT，重新打开也 ENOENT。保留真实 comm/ppid 检查、只读限制、children2/reaped3、unknown0、帧/进程及 namespace 堆平衡。单元测试验证相同数字 PID 的新 incarnation 不会复用旧节点，目录枚举包含 stat。定向默认产物 SHA256 RV `97618dc001d0d4c9b92644fb3b3ecde9e9af6919c46954ddfae4a8b649b3c75a`，LA `746b09668a5f05a35c6eb3458733027d7481e589a29a3f7a644aec0fdd69a87e`。


同批 wait4 `run.xZB9iX2P`（dirty 归档 `2251c890d331018e6c4b3096d52a3503755af575762d6cd2dad1488d2e8f5afa`）任务/取回均0。原 ELF/库逐文件摘要、符号链接、清单和 boot-plan 与 `run.6LmHO4kh` 完全相同，夹具前后 SHA `0ecf94f8a660973bab2ca3bf55f02d55f7dbbb9ac5beb1cc63bf7fde3e7439bb`，原串口 `26de8b4afc61113d7536e0635893f9d5216294a16a9ca30838bbc12312521b5f`。证据 `logs/remote/run.xZB9iX2P/logs/ltp-probe.7uRKV5q9/`。实际探针 LA 内核 SHA `6f86a422ed098509f11131495aa24dff50d553a177baaaa7ee71173e2b60e393`。

| 原 ELF | musl | glibc |
|---|---|---|
| wait401 | 3 TPASS、exit0、unknown0 | 3 TPASS、exit0、本次审计 4 次 115（clock_nanosleep） |
| wait402 | TPASS、exit0、unknown0 | TPASS、exit0、unknown0 |
| wait403 | tainted ENOENT，TBROK/exit2 | tainted ENOENT，TBROK/exit2 |

两 wait401 父、子成功完成原等待流程，原 ENOENT/TFAIL 消失。glibc 新露出的 115 与原轮询辅助 `usleep(1000)` 一致，编号见 [Linux v6.12 asm-generic UAPI](https://github.com/torvalds/linux/blob/v6.12/include/uapi/asm-generic/unistd.h)。仅记录这次运行的次数；未实现 115，也未修改该调用的行为。两 wait403 的 INT_MIN 断言仍未执行。六项均资源平衡、无用户故障、超时或完整性问题，保持正式裁定空值。

原 core `run.SDrRTGvs`（dirty 归档 `09d1f6baa5c4e5aded7460868f1676c457bb9372685b36dbec1f3708b7999446`）任务和取回均0。musl、glibc 两组的 `exit01`、`getpid01`、`getppid01` 分别各有 1、100、1 条 TPASS，六项均 exit0、unsupported0、资源平衡，合计 204 条 TPASS。原 ELF 和库摘要、符号链接、选择清单、boot-plan 与 `run.1VFhRBZX` 完全一致。夹具前后 SHA `38664f7d62ac414112c6cf4b69dd699ff470e1e9ca8e3d466f6f9608cae82a7d`；原串口 SHA `bc35464d30fbf6c067d465b458a9d56b00c7e216c62f59ba61d4c3e215154608`，完整证据在 `logs/remote/run.SDrRTGvs/logs/ltp-probe.6yg1vpDw/`。两批实际探针内核 SHA 一致，三轮恢复后的默认 RV/LA 产物也分别一致。

两批均取自 LA `pre-20250615` 的只读原资产，来源 ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，资产 SHA `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。全量 LTP、平台评测和原盘 basic 本轮均未运行。原盘缺失 `/dev/vda2` 对 mount/umount 的影响沿用既有证据。AI 参与定位、设计、实现、回归及记录，详见 [AI 使用记录](../ai-usage.md)。

## 提交草案

```text
feat(procfs): report live task state in pid stat

Expose the first six stat fields from the process family's live state.
Bind proc handles to a task incarnation so reaped handles cannot follow PID reuse.

Verify R/S/Z transitions and reaping on RV64 and LA64. Both original LA64
wait401 and wait402 pairs exit 0, and the six original core cases remain clean.
The two wait403 cases still stop at the missing tainted file. The glibc
wait401 run still observes clock_nanosleep ENOSYS. Full LTP and platform
testing were not run.

AI assisted diagnosis, implementation, verification, and documentation.
```
