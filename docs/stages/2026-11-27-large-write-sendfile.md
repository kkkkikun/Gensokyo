# 2026-11-27 Phase 3f 普通文件大块写入与 sendfile

## 现象与实现

Phase 3e 原盘 `run.RQCJQeRo` 四组均在 `lmdd` 打出 `write: wanted=8192 got=4096`，输出零写带宽并使 `lat_pagefault` 判断 `/var/tmp/XXX` 过小。系统调用审计同时出现 `71`，原盘执行序列包含 `cp hello /tmp`。内核 `Files::write_file` 曾把暂存页大小用作整次调用的返回上限，`syscall::dispatch` 也缺少 `71` 的分发。

- `file.rs::write_file` 为普通文件的 `write(64)` 循环复用 4 KiB 缓冲，按用户页边界分段。首段失败返回错误，后续失败返回已提交的前缀。共享描述符游标按实际写入推进，追加从本次入口取得的 EOF 开始。定位和向量写入沿用各自的 4 KiB 短传输边界。
- `syscall.rs::dispatch` 将 `71` 纳入 `FileRequest`，`file.rs::sendfile` 使用同一单核、非抢占的内核根页表服务路径。RV64 与 LA64 共用 LP64 小端有符号偏移及后端，只有用户探针发起系统调用的指令不同。显式偏移先验证读写权限，成功后回写，隐式偏移更新输入打开描述符。输出文件只按成功写入量更新游标。等待只发生在零进度时，管道和流套接字复用现有背压及 `SIGPIPE` 路径。
- `proc-stat` 双架构探针检查单次 8192 B 写入、跨页 `EFAULT` 前缀、追加、文件内容及 EOF、两种输入偏移、管道短传输与非阻塞重试、阻塞管道唤醒、流套接字、错误输入及只读下层输入。

## 可复现证据

以 `a9d6fca7eab16dab85959db8bef7224141c91aa8` 为基线，实际被测代码含未提交 Phase 3f 增量。固定远端镜像为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。Rust `nightly-2025-05-20`，远端 QEMU `10.0.2`，原盘及定向 QEMU 均为单 hart、1 GiB 客体内存。原盘基线沿用 240 秒组预算、300 秒外层超时，复用 `run.OUXVQt2c`。

- 本地 `make check` 通过 338 项 Rust 宿主单测与双架构默认 Clippy。双架构 `contest` Clippy 和 29 项脚本回归通过。初次 `contest` Clippy 的闭包错误类型推断为 `i32`，明确为 `Result<(), i64>` 后通过。日志为 `logs/phase3f-{make-check,initial-contest-clippy,local-regression}.log`。
- 本地 QEMU 9.2.1 用同一只读定向镜像运行 RV64 前后版本。Phase 3e `run.RQCJQeRo` 默认内核在 8192 B 写入断言退出 99，Phase 3f 内核退出 0，探针日志分别为 `logs/phase3f-old-rv-probe.serial.log` 与 `logs/proc-stat.zdxkhU2e/riscv64/serial.log`。本机缺 LA64 交叉 GCC，双架构定向探针由远端验证。
- 本地 RV64 的 `positioned-probe`、`positioned-vector-probe`、`writable-probe` 的串口检查通过。LA64 的独立 `positioned-vector-probe` 在本地缺编译器，日志为 `logs/phase3f-local-file-probes.log`。

| 串行命令（均以 `</dev/null` 启动） | 运行 ID | 结果 |
| --- | --- | --- |
| `bash scripts/remote.sh pthread-check` | `run.yfuiQhYl` | 任务及取回状态均为 0。双架构出现 `LARGE WRITE AND SENDFILE FILE PIPE SOCKET OK`，各回收 38 个任务、未知调用 0、帧与根堆平衡。 |
| `bash scripts/remote.sh lmbench-baseline run.OUXVQt2c` | `run.S8NipMjR` | 任务及取回状态均为 0。四组来到了 `lat_ctx`，各组在 240 秒预算内未输出切换时延结果。QEMU 均退出 0，帧与根堆平衡。 |
| `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | `run.5tYIHLNk` | 任务及取回状态均为 0。每架构 8 组默认入口、86 次 ELF 执行、只读原盘哈希及帧与根堆回收检查通过。两架构的两组 BusyBox 中原有的 4 次未支持调用 `71` 均降至 0。 |

三轮共用的源码归档 SHA-256 为 `4c3a3f731c938b7da66b07e200c7819afa009dcc49bbbdaa7594bdee4dc97d59`。定向证据位于 `logs/remote/run.yfuiQhYl/logs/proc-stat.UxrXPF1P/{riscv64,loongarch64}/serial.log`。原盘证据位于 `logs/remote/run.S8NipMjR/logs/lmbench-{riscv64.KoWsW5m0,loongarch64.AmZySDGH}/{musl,glibc}.serial.log`。默认入口证据位于 `logs/remote/run.5tYIHLNk/logs/default-entry.vOq7KpRg/`，可核对两架构的串口、摘要及版本。两架构的压缩资产校验均通过，解压原盘前后 SHA-256 均一致。阶段文档在归档生成后整理。

三轮默认内核逐字节一致。

- `kernel-rv` SHA-256 为 `adcc779e3604a119b1293222f205f620aee4424bd73856b87055ad7edd1c64b1`
- `kernel-la` SHA-256 为 `7ccb4ff5ca6e7bca3db80f94a71ce9e0ac505be5d1be9eadc60da9b2f7975576`

| 实测项目 | RV64 musl | RV64 glibc | LA64 musl | LA64 glibc |
| --- | ---: | ---: | ---: | ---: |
| `lmdd` 写带宽（KB/sec） | 65052 | 64200 | 40154 | 41718 |
| `lat_pagefault`（µs） | 0.6173 | 0.2578 | 0.6152 | 0.5596 |
| `bw_pipe`（MB/sec） | 17.74 | 17.96 | 11.55 | 11.34 |

四组均无 4096 B 短写告警、`lat_pagefault` 文件过小提示或未支持系统调用。按原盘脚本顺序，`lat_mmap`、`lat_fs`、两组 `bw_file_rd` 和两组 `bw_mmap_rd` 都有输出。随后均打印 `context switch overhead` 并超时，无组结束标记。

## 边界与后续

- `sendfile` 当前是页缓冲复制，支持普通文件输入、文件及现有字节流输出。显式偏移按 LP64 处理。数据报、零拷贝和带非普通文件输入的 `splice` 语义留待后续。RAMFS 继续执行原有单文件和总量配额。
- 普通文件 `read(63)` 仍可能只返回 4096 B。原盘 RV64 musl 的 `bw_file_rd` 在正数短读时按请求量扣减剩余字节。这些串口行证明测项执行到输出，读取吞吐数字还需按实际消费量复核。只读提取的二进制对应哈希一致的 RV64 原盘，证据为 `logs/phase3f-rv-musl-bw-file-read.disassembly.log`。
- `lat_ctx` 超时现场中，RV64 musl 的子任务停在 `poll`，另三组的子任务为 `ready` 且未保存用户上下文。先独立运行该测项以区分组预算累计与停驻问题。此次未提交比赛平台。
