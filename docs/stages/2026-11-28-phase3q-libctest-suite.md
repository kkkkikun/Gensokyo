# 2026-11-28 Phase 3q libctest 原盘包装脚本与严格逐例门禁

## 背景与入口

先按功能划分 Phase 3f–3p 的累计源码和文档，建立七个本地 Conventional Commits，末笔为 `9b82eb3`。拆分后的五个代码快照分别运行 `make check` 和双架构 `contest` Clippy，另跑 Python 回归与 shell 检查。预演日志、提交范围和完整提交标识在 `logs/phase3p-commit-prep.ySmkeHac/`。此阶段的改动从 `9b82eb3` 接续，仍留在未提交工作树。

四份 pre-20250615 原盘都有 `libctest_testcode.sh`。其执行没有 shebang 的 `./run-static.sh`、`./run-dynamic.sh`。只读提取的四份清单依次各有 107/110 个静态/动态用例，217 对模式和用例名称在四份盘内容中顺序一致。原 `libctest-baseline` 的独立 musl 观察入口保留。新增 `libctest-suite` 直接执行原包装脚本，`libctest-cases` 用原 BusyBox `sh` 分别解释两份原子脚本，后者用于分离包装脚本和测试结果。两个入口均接收 `run.OUXVQt2c` 复用原压缩盘。RV64 musl 复用 soft-float 解释器绑定，LA64 使用原 musl 解释器路径，glibc 另接只读 `/usr/lib64`。

`scripts/check-libctest-suite.py` 从原盘提取的脚本读取精确的案例清单，验证实际 START/END 的顺序、每例单一 `Pass!` 和失败记录，并核对外层结束、未支持调用、活跃进程与根帧根堆。独立子脚本可在所有子测各自通过时记录 `Exited(1)`，因此判定保留每例真实结果与 shell 结束状态。包装脚本模式还要求真实组边界和 END 后退出 0。用两份旧 musl 实际子脚本串口重放通过，缺少 `Pass!`、乱序和缺少堆审计的反例被拒绝。29 项 Python 回归、shell 语法和 `git diff --check` 通过。本轮只改验证脚本与文档，默认 14 组及本地默认内核来自 Phase 3p。

## 比赛服务器实测

容器 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，QEMU 10.0.2，Rust nightly-2025-05-20。CPU 配额与亲和性均为 16 个逻辑 CPU，来宾 1 GiB 单 hart。两次试跑依次完成再启动下一次，stdin 为 `/dev/null`，压缩资产与来宾盘只读，盘 SHA-256 前后吻合。

- `run.XnSnneVy`，`libctest-suite run.OUXVQt2c`，归档 SHA-256 `e8b9c1a378ee107af5b0bdf89076ea889765129503de700a761c41fbbe0ce518`。RV64 两种 libc 报 `run-static.sh` 和 `run-dynamic.sh` not found，LA64 musl 报 Exec format error。三组都有组标记和外层退出 0，用例开始数均为 0。LA64 glibc 执行 217 个用例，静态 88/107、动态 90/110，QEMU 用时 58 秒，未支持调用 10 条均为 216。
- `run.2rcKsoEa`，`libctest-cases run.OUXVQt2c`，归档 SHA-256 `0c38f0d05d24810cd275e6cc5c20e5326e27a351223bab9f3100ff3ff88882b2`。两架构共四组，逐例结果见下表。

| 架构和 libc | 静态 | 动态 | QEMU 用时 |
| --- | ---: | ---: | ---: |
| RV64 musl | 107/107 | 110/110 | 17 s |
| RV64 glibc | 87/107 | 90/110 | 50 s |
| LA64 musl | 107/107 | 110/110 | 16 s |
| LA64 glibc | 88/107 | 90/110 | 57 s |

两次严格门禁的任务状态均为 1，证据取回状态均为 0。详细失败用例、运行参数、只读清单和资源审计见 `logs/remote/<run_id>/`。216 号对应本机 Linux asm-generic UAPI 的 `mremap`。glibc 失败还包含 locale、stdio、正则、线程取消等样本，具体根因需逐例确认。当前默认入口先沿用 Phase 3p，下一轮可分开定位 BusyBox 无 shebang 的用户态行为和 glibc 未支持调用。未运行官网评测。
