# 2026-11-27 Phase 3o Iozone 原盘八段门禁

## 执行入口

Phase 3b 实测为自动段与第一个四进程吞吐段，两种命令各在 RV64/LA64 × musl/glibc 运行。当前增加 `scripts/iozone-probe.sh <arch> <image> suite` 与 `scripts/remote.sh iozone-suite run.OUXVQt2c`，执行原版 `iozone_testcode.sh` 中完整八段。原 `iozone-baseline` 入口仍使用两段。八段模式按架构沿用原解释器、运行库布局，LA64 额外绑定原盘 `/usr/lib64`。原盘、原脚本和四个原 ELF 保持原样。临时计划只在独立服务器快照中写入。每组 300 秒来宾预算、330 秒宿主超时，记录实际 QEMU 耗时。来宾盘只读且比较前后 SHA-256。

`scripts/check-iozone-suite.py` 核对组与段落顺序、原命令参数、逐项结束标记、自动段完整正数行，以及每个四进程段所选工作负载应有的父、子进程正吞吐。外层命令退出 0 后仍检查未支持系统调用及命名空间的帧、堆和活跃进程。脚本末尾的 `throughtput` 来自原盘拼写。向量段即使输出普通写入结果，也须提供真实 pwritev/preadv 测量才计作通过。摘要保留原 ELF 的不可用报文及缺少的测量项。

## 服务器观测

基线 `a9d6fca7eab16dab85959db8bef7224141c91aa8`，测试 Phase 3f–3o 未提交快照，归档 SHA-256 为 `73c733b6e1d36236924c9c6e03a9345f02c86b63d7a7ac837f39b06bc2146d32`。固定容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，Rust nightly-2025-05-20，QEMU 10.0.2。Docker CPU 配额和亲和性均为 16 个逻辑 CPU，来宾 1 GiB、单 hart，stdin 为 `/dev/null`。复用 `run.OUXVQt2c` 的两份 pre-20250615 压缩盘，依次执行四组。

| 来宾 | 逐段测量 | 外层结果 | QEMU 用时 |
| --- | --- | --- | ---: |
| RV64 musl | 7/8 | 退出 0 | 108 s |
| RV64 glibc | 7/8 | 退出 0 | 113 s |
| LA64 musl | 7/8 | 退出 0 | 119 s |
| LA64 glibc | 7/8 | 退出 0 | 122 s |

`run.tIkMFRvq` 的严格门禁退出 1，取回状态 0。四组均输出原脚本的组结束标记，未支持系统调用为 0，原盘前后哈希一致，帧堆和活跃进程回收通过。前七段共 28/28。第八段全部打印 `Selected test not available on the version.`，随后只有普通 initial writers 与 rewriters 的测量。当前检查器新增的不可用分类以同一份服务器原始串口重放核对，复验摘要在 `logs/phase3o-server.nbv4N7Mt/replay/`。

## 原 ELF 与内核对照

从四份原盘文件只读提取 ELF 并保留指纹，动态符号表没有 pwritev/preadv 导入，字符串只在命令帮助中列出测试编号。用同一源码的本地隔离副本和 QEMU 9.2.1 直接运行原盘 `./iozone -t 4 -i 11 -i 12 -r 1k -s 1m`。四个原 ELF 均在该选项下提示不可用、输出普通写入、退出 0。指纹和本地用例串口分别在 `logs/phase3o-server.nbv4N7Mt/elf-audit/` 和 `logs/phase3o-server.nbv4N7Mt/vector-local.KwyNykOJ/`。

同一服务端源码归档随后执行 `scripts/positioned-vector-probe.sh`，`run.5tpIao1w` 双架构原生向量 I/O 探针及重建默认内核通过，任务和取回状态均为 0。该探针单独覆盖真实定位向量 I/O、共享位置与错误路径。当前限制由上述四个原 ELF 的实现决定，现有内核向量 I/O 入口有独立的正向证据。

本地 `make check`（341 项宿主测试、双架构默认 Clippy）、29 项 Python 回归、shell 语法和 diff 检查通过。Iozone 保留独立门禁。两种 libc 的独立用时合计 RV64 221 秒、LA64 241 秒，尚未测量与默认 12 组串联的总耗时，并且四个原盘向量段均不可用。默认构建配置与本地默认内核保持 Phase 3n，未执行官网评测。
