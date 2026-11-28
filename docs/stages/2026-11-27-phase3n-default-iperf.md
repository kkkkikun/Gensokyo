# 2026-11-27 Phase 3n 默认 iperf3 与 LA64 启动栈回归修复

## 默认执行与判定

两份默认启动计划在 Netperf 后追加 `iperf-musl` 与 `iperf-glibc`，由相应 BusyBox 解释原盘 `iperf_testcode.sh`。两组各有 45 秒预算。RV64 复用已有 musl soft-float 可选解释器路径，LA64 glibc 独立绑定原盘 `/glibc/lib` 到 `/usr/lib64`，父目录 `/usr` 在该组绑定到 `/glibc`。组外命名空间维持已有绑定，原 ELF、原脚本与原盘均保持。

原盘脚本启动 `iperf3 -s -D` 后运行六项 TCP/UDP 子测，无停止后台服务的命令。检查器要求按原顺序报告六项成功、完整 START/END、BUSYBOX 命令结果在 END 后、未知系统调用为 0、无活跃进程与净帧占用。期限触发时核对实际到期条件，并在摘要保留外层 `timed-out`；正常退出也可通过。Netperf 仍须实际退出 0。历史四份网络串口可重放通过；改成子测失败、END 前终止、未到期限或非零退出的内存反例均被拒绝。

每架构配置 12 组，LTP 每组仍为 12 个原 ELF，每次默认启动期望 98 个内核记录的 ELF 执行。配置行预算合计 530 秒，目录/LTP 计时仍按 ELF。服务器原盘检查为每次来宾启动 450 秒外层期限。六项 iperf 子测通过后，后台服务仍可占用剩余组预算，实际接入下一套前需观察整次启动耗时。

## LA64 栈保护页

首轮仅将定长计划扩到 12 组，RV64 原盘通过，LA64 在 `proc-stat` 与原盘默认启动都触发 `store-page-invalid`，失败分别保存在 `run.ZtAJpB22` 和 `run.iwWLYElS`。失败 LA64 内核的 `boot_stack_bottom=0x802f6000`，故障地址为下方保护页 `0x802f5000`，陷阱 PC `0x80245070` 位于 `loongarch64_trap_entry`。定长数组内联了每组绑定，扩大后常驻于 `run_plan` 栈帧。反汇编显示同工具链下 Phase 3m 为 15,152 字节，12 组定长版本为 16,880 字节，修复版本为 11,008 字节，记录在 `logs/phase3n-server.LQBd0na8/stack-diagnosis/run-plan-prologues.txt`。

`boot_plan::parse` 改在已初始化的堆上一次有界、可失败预留 12 个 `Group` 的存储。每条组记录仍借用输入原文，绑定校验和组数、名称、配置字节上限保留。分配错误经 `PlanError` 在打开设备前返回，不发布部分计划。保持 64 KiB 启动栈和保护页，仅将随组数增长的存储移出栈。使用服务器取回的同一个 LA64 C ELF 与同一只读本地夹具，QEMU 9.2.1 下失败内核复现保护页，修复内核完成整个探针并退出 0，夹具和 ELF 哈希不变。证据目录同上，含 `original.serial.log` 与 `fixed.serial.log`。

## 最终实测

HEAD 为 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，被测代码为其上的 Phase 3f–3n 未提交工作树。最终归档 SHA-256 为 `9fa0839ba72d70fb95c85abd24fc082f64fda219a95b274c20025501685f37ba`。测试容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust nightly-2025-05-20，QEMU 10.0.2。三项通过相同归档严格串行，Docker 配额和亲和性为 16 逻辑 CPU，来宾 1 GiB 单 hart。以 `scripts/remote.sh` 的入口运行，stdin 重定向到 `/dev/null`。本地限核复现 runner 为 `logs/phase3n-server.T2lj2khz/run-series.sh`。

- `run.zNSWcLmr` 的 `pthread-check` 通过 341 项宿主测试、双架构默认及 contest Clippy 和各定向用户探针，含 LA64 `proc-stat`。
- `run.Js6wOQUO` 的 `default-entry-check run.OUXVQt2c` 复用 pre-20250615 只读原盘，双架构各 12 组。每种组合 Netperf 5/5、iperf 6/6，四组 iperf 共 24/24，后台服务均在 END 后由期限回收。LTP 保持每组 131 TPASS，根堆、帧及活跃任务回收通过。原盘前后 SHA-256 一致。
- `run.il2jLA6C` 的 `contest-boot` 复用 `run.hfFyntK6` 既有上游 Basic 源码资产，双架构最小盘各完成两组、空盘和无盘正常退出。

任务和证据取回均退出 0，见 `logs/remote/<run_id>/run.txt` 与串口。首轮最小盘任务 `run.6Mk6KCn5` 也通过，保留为未命中较深栈路径的对照。最终本地 `make check`、29 项 Python 回归与 `make all` 通过，默认内核已重建，前一阶段副本在忽略日志目录。Basic 离线裁定仍各 30/32，剩余 `mount`、`umount`；本轮无官网评测。
