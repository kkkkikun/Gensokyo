# 2026-11-27 Phase 3f–3l 比赛服务器验收

## 快照与运行配置

接手后先核对空暂存区、35 个变更文件、两份默认内核和预存未跟踪文件 `72`、`73`。被测版本为 `a9d6fca7eab16dab85959db8bef7224141c91aa8` 加 Phase 3f–3l 未提交工作树，冻结归档 SHA-256 为 `e0db579e22ac2815839bc7237ed4e4a40cc236b83f5979fdb1d52481b18fa970`。自动审批起初因上传授权范围拒绝启动。用户明确授权该归档后，验证既有 SSH 主机密钥，上传一份归档并在后续快照中复用。归档包含跟踪文件和交接清单中的新增文件。

临时 runner 从 `scripts/remote.sh` 派生，保存在本地忽略目录 `logs/phase3l-server.BFUaMqg3`。六项依表顺序执行，每项退出并取回证据后再启动下一项。容器固定为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust 为 `nightly-2025-05-20`。Docker 同时设置 `--cpus=16` 和 `--cpuset-cpus=0,1,…,15`，六份任务日志均打印 `Cpus_allowed_list: 0-15`。五项原盘任务复用 `run.OUXVQt2c` 的 pre-20250615 压缩盘，压缩盘只读挂载，解压盘以只读方式接入单 hart、1 GiB 的来宾，前后 SHA-256 均一致。

## 六项结果

复现入口为 `scripts/remote.sh` 中的同名任务，五项原盘任务传入 `run.OUXVQt2c`，stdin 重定向到 `/dev/null`，使用上述临时 runner 的 16 CPU 设置。正式日志和 `run.txt` 均在本地 `logs/remote/<run_id>/`。六份取回状态均为 0。

| 入口 | Run ID | 退出码 | 已核实结果 |
| --- | --- | ---: | --- |
| `pthread-check` | `run.yYQoJv8k` | 1 | 340 项宿主测试、双架构默认及 contest Clippy、双架构 pthread、proc-stat、wait-rusage 通过。RV64 ABI 夹具在 NOFILE 断言退出。 |
| `net-baseline` | `run.QdIiqKrd` | 0 | RV64/LA64 × musl/glibc 各 netperf 5/5、iperf3 6/6，共 44/44。iperf 结束标记之后按组预算回收后台进程。 |
| `unixbench-baseline` | `run.3xjaIMBk` | 0 | 双架构 × 双 libc 共 32/32 项代表程序通过。 |
| `lmbench-context` | `run.roDTr6cc` | 0 | 双架构 × 双 libc 的 2、4、8、16、24、32、64、96 进程档位共 32 条测量，全部通过。 |
| `lmbench-baseline` | `run.tDhOcwUB` | 0 | 四组原盘脚本在 240 秒来宾组预算内均输出组结束标记、退出 0，并各输出 8 档 `lat_ctx`。 |
| `default-entry-check` | `run.zIdJ9oDD` | 0 | RV64、LA64 各完成 8 组，默认入口检查器通过。两架构各两个 basic 组均记录 `mount: Exited(-100)`，本轮未运行 basic 上游检查器。 |

原盘任务的帧与根堆回收通过，来宾报告未支持系统调用计数为 0。完整 lmbench 的 RV64 双 libc 均报 `/tmp/hello: not found`，LA64 musl 报 `Exec format error`，LA64 glibc 的串口无该报错。四组均输出 `Process fork+/bin/sh -c`，其中三组含上述子命令错误。

## NOFILE 夹具诊断与待验范围

`run.yYQoJv8k/logs/abi-probe.vVNZvLVF/serial.log` 记录 `ABI FAIL prlimit64 NOFILE` 和 `Exited(99)`。`tests/user/abi-compat.c` 保留默认和原值 128、越界值 256 的断言，Phase 3i 的 `fd::MAX_FDS` 与 `NoFile::default` 对应 256，超过 256 才触发上限拒绝。在冻结归档的本地隔离副本中，将夹具的默认和原值断言更新为 256、越界输入更新为 257。以 QEMU 9.2.1 运行 `QEMU_CONTEST_DEVICES=0 QEMU_DISK_READONLY=1 bash scripts/abi-probe.sh </dev/null`，RV64 输出 `ABI USER PROBE OK`。证据保存在 `logs/phase3l-server.BFUaMqg3/abi-local.oWwVhMUz`。诊断副本未上传，工作树中的夹具仍是冻结版本。

远端 `pthread-check` 的 `&&` 链在 ABI 处停止，后续 `msync-probe.sh`、附加的双架构 `fd-probe.sh` 和结尾 `make all` 未执行。此前双架构 `proc-stat` 已实际编译并验证第 4 个 ABI word 的 `pselect6`；独立 LA64 `fd`、`nofile`、`pipe` 夹具仍待覆盖。仓库中的内核、探针、默认启动计划与默认构建产物保持交接版本，已取得的证据属于此冻结快照。
