# 2026-11-28 Phase 3p 默认 libc-bench

## 默认入口

原盘 RV64/LA64 × musl/glibc 四份 `libcbench_testcode.sh` 均由各自 BusyBox 输出组边界，中间调用原 `./libc-bench`。此前 `run.3h2cdW1y` 的独立直接执行在四组均实测 27 项，计时行之和约 11–37 秒。本阶段把包装脚本加入两份默认计划，在 iperf 后各追加 `libcbench-musl` 和 `libcbench-glibc`，每个命令预算 90 秒。复用现有双架构原盘动态加载器路径，为两个组保留各自 `/bin` 和 `/bin/sh` 绑定。原盘及测试 ELF 保持可复用。

解析组上限随默认组数增至 14，仍保留每组最多 8 个合并绑定、12 个 LTP 名称和 4096 字节计划上限。延续 Phase 3n 的有界堆组表与 64 KiB 启动栈保护页。配置行预算之和为 710 秒，目录和 LTP 预算按 ELF 执行，完整默认来宾仍用 450 秒宿主期限。验收脚本现在为每个原盘默认来宾记录实际 QEMU 宿主耗时。

`scripts/check-default-entry.py` 要求两组顺序、真实外层命令在 END 标记后退出 0、未支持系统调用为 0。核对固定 27 个标题和参数，包括重复运行的字符串及正则模式，每个对应一行正数计时与内存字段。历史四份原始测量行可重放通过，零计时、缺行、参数不同的内存反例均被拒绝。新增 2 个命令后每架构核对全部 100 个 ELF 执行记录和根帧、根堆回收。既有 Basic、LTP、BusyBox、Lua 和网络组判定沿用。

## 验证

基线 HEAD 为 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，受测为其上的未提交 Phase 3f–3p。最终归档 SHA-256 为 `c761de3c5254770d33e0ecc1326918b0377cfed1157c62bbd5bf452a675434c5`。固定比赛容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust nightly-2025-05-20，QEMU 10.0.2。Docker CPU 配额和亲和性均为 16 个逻辑 CPU，来宾 1 GiB 单 hart。以下三项共用归档，测试和证据取回后再启动下一项，stdin 使用 `/dev/null`。

- `run.ukHh84sk` 的 `pthread-check`。341 项宿主测试、双架构默认及 contest Clippy、已有双架构定向探针均通过。
- `run.JCCSfCVw` 的 `default-entry-check run.OUXVQt2c`。两份官方 pre-20250615 原盘前后 SHA-256 一致，双架构各跑完 14 组，四组 libc-bench 共 108/108 正数测量。完整默认启动的宿主 QEMU 耗时 RV64 181 秒、LA64 176 秒，均在 450 秒期限内。LTP 各 131 TPASS、Netperf 20/20、iperf 24/24，根帧与堆平衡。
- `run.4gMoYKux` 的 `contest-boot`。复用服务器历史 Basic 源码构造夹具，双架构最小盘各两组，空盘和无盘正常关机。

三项任务和证据取回状态均为 0，原始证据位于 `logs/remote/<run_id>/`。本地 `make check`、341 项宿主测试、29 项 Python 脚本回归、`make all` 和 diff 检查通过。重放实测原盘串口并运行上游 Basic 检查器，四组仍各 30/32，剩余 `mount` 和 `umount`。复现入口为 `logs/phase3p-server.Rn3dLgxy/run-series.sh`，同目录保留新旧默认内核指纹和复判摘要。原盘 Iozone 仍由独立门禁运行。未运行官网评测。
