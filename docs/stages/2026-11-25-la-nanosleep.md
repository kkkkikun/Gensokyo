# 2026-11-25 LA 原 nanosleep 小批

承接[捕获 SIGINT 和休眠中断](2026-11-25-caught-sigint.md)。从同一 LA 发布盘选择 musl/glibc 的 `nanosleep01`、`02`、`04`。01 走完整原定时采样，02 用真实子进程、SIGINT、EINTR 和余量误差校验，04 分别测试负秒、满十亿纳秒和负纳秒。保留原二进制、运行库、断言及参数。

复用已有白名单 profile 和只读子集，新增 WSL `bash scripts/remote.sh ltp-la-nanosleep run.RDUEbjw6`。每项 15 s，01 原默认样本请求时长合计 8.25 s；既有 wait4/core 仍是 5 s。没有新增 QEMU 配置或 ELF 启动机制。

原资产 `pre-20250615`，ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，压缩盘 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`。固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8CPU/16GiB、非特权、断网、nightly2025-05-20、QEMU10.0.2，guest 1GiB/smp1。

参照 [LTP 20240524 nanosleep](https://github.com/linux-test-project/ltp/tree/20240524/testcases/kernel/syscalls/nanosleep) 的 01、02、04。源 SHA256 分别为 `8eaf68718ea63371961ad017442734a4698b7761f833a439ca137d2f8e1cab94`、`4717fcd80d5c453201e707101dcca390957c586b7909809137bd7ac8709106dc`、`dc8bf859a97001a46a1297da07020c949887f20d17ebee2b9792cee3faea4203`。原程序结果以运行证据为准。

## 结果

`run.8bDuWtoW` 任务和取回均0，dirty 源码归档 SHA256 `4a3cac37221b91a64791c684336798744c0e8ea5278fc1d244584e122e9e7a03`。原六项 exit0，共 24 TPASS，资源平衡，无 TFAIL/TBROK/TCONF、超时、用户故障或完整性问题。

| 原 ELF | musl | glibc |
|---|---|---|
| nanosleep01 | 7 组 TPASS，未知调用 167 | 7 组 TPASS，未知调用 435/167/179 |
| nanosleep02 | EINTR 及余量各通过，实际休眠 1006162 μs、余量误差 3479 μs | EINTR 及余量各通过，实际休眠 1008230 μs、余量误差 3582 μs |
| nanosleep04 | 3 个 EINVAL 条件通过 | 3 个 EINVAL 条件通过 |

02 和 04 共四项 unknown0。两套 02 的余量误差均小于原测试 250 ms 容差。原 ELF、运行库及符号链接摘要保存在 `logs/remote/run.8bDuWtoW/logs/ltp-probe.sbqeCVTo/`。串口 SHA256 `f1cded92e09b812bcadad32e7fc5c193cb8b4d98b3b025443e8ddb66b800f852`，只读子集盘前后均 `722930479a2f05e37ba88d6d915459a9b6b9bc2cd200d40436e1b550784826a7`。

实际 LA 探针内核 SHA256 `72b1e3301a8c1c68812f766c5e6899b4753b8f0582b3735ecd9b15e09b6ccab4`，与最终原 clock 小批相同。恢复出的 RV/LA 默认产物也与[上一轮最终定向](2026-11-25-caught-sigint.md)分别一致。本轮新增了选择清单和服务器入口，内核源码沿用上一阶段。脚本语法、29 个本机 Python 检查和新小批实际运行通过，沿用上一轮同内核二进制的 wait4/core 及定向证据。全量 LTP、原盘 basic 和平台未运行，保留两套 wait403 及原盘缺分区结果。

## 提交草案

```text
test(ltp): add original LA nanosleep smoke cases

Run nanosleep01, nanosleep02, and nanosleep04 for both libc flavors
with time for all the original samples. The six original ELFs exit
0 with 24 TPASS, including EINTR and the remaining-time checks.
Retain the optional helper syscall observations and existing failures.
Full LTP and platform testing were not run.

AI assisted case selection, verification, and documentation.
```
