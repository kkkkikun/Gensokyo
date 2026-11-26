# 2026-11-25 按路径截断文件

## 基线与实现

原 LA `pre-20250615` 盘选择 `truncate02`、`truncate02_64`、`ftruncate01`、`ftruncate01_64`，musl/glibc 各四项，每项 15 s。基线 `run.SnnOSV0p` 的四个按路径样本均退出 1，分别在缩短到 256 B 与扩到 512 B 时收到未支持的 45 号调用。四个按描述符样本均退出 0，共 8 TPASS。该结果把缺口定位到 pathname 入口。含身份降权、符号链接环和 RLIMIT_FSIZE 的 `truncate03`、需要 socket 的 `ftruncate03`、需要挂载及特定配置的 `ftruncate04` 留作独立覆盖。

[系统调用分发](../../kernel/src/syscall.rs)接受两架构共有的 asm-generic 45。[文件服务](../../kernel/src/file.rs)在复制路径前拒绝负长度，通过当前目录身份或绝对路径解析 inode，区分目录和非普通文件后直接调用已有 `FileSystem::truncate`。与先打开文件再截断相比，此路径不占用 FD 槽，不借用打开描述，也不推进已打开副本的游标。现有可写 RAM 后端负责扩展补零、单文件和总容量、映射计数和失败原子性，原 ext4/FAT 和虚拟节点仍由各后端的只读策略约束。用户路径使用现有长度与页权限校验，无新增 `unsafe`、共享状态或双架构陷阱差异。

当前身份模型只有不可变 root，完整 DAC、符号链接解析、RLIMIT_FSIZE 与 Linux 的映射失效截断策略不在本阶段范围内。RAM 文件在活跃共享映射下改变长度仍由后端返回 `EBUSY`。原有 `ftruncate` 和 `O_TRUNC` 分支沿用各自检查。

## 服务器验证

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，nightly-2025-05-20，QEMU 10.0.2，容器 8 CPU / 16 GiB，guest 1 GiB / SMP 1。以下任务和证据取回均退出 0。基线四个失败从真实 ELF 的退出及串口区分。

- `bash scripts/remote.sh ltp-la-truncate-base run.RDUEbjw6` 基线 `run.SnnOSV0p`，源码归档 `60669f17e1502f65e9dcd71f6d4917d966690a94cd87f3bd7c7dc56fb2a8feef`。最终同组 `run.y4OZa5UH`，8 个 ELF 全部退出 0，16 TPASS，未支持调用、超时、TFAIL、TBROK、TCONF 均为 0。两轮同一发布盘 ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，压缩盘 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`，8 个原 ELF 的 SHA256 逐项相同。每轮子集镜像在 QEMU 前后的哈希一致，进程资源检查均平衡。原始明细与输入 SHA256 位于 `logs/remote/run.SnnOSV0p/logs/ltp-probe.1YhB7u1b/` 和 `logs/remote/run.y4OZa5UH/logs/ltp-probe.fcI51jm9/`。
- `bash scripts/remote.sh fd-check` 定向 `run.zKqSDZXq`。fmt、304 个宿主测试、默认和比赛配置四组 Clippy、RV64/LA64 文件探针及双构建通过。探针覆盖相对和绝对路径、缩短 EOF、扩展补零、两个共享描述符的游标、错误后的数据与游标，以及 `EFAULT` / `EINVAL` / `ENOENT` / `ENOTDIR` / `EISDIR` / `EFBIG` / `EROFS`。两架构实际退出 0，帧、进程和命名空间堆回收正常，夹具内容保持。串口见 `logs/remote/run.zKqSDZXq/logs/fd-probe.GpMapk8H/{riscv64,loongarch64}/serial.log`。
- 定向和最终原盘共享未提交源码归档 SHA256 `929d50e2290c8dc9282f832784259ecf92c9a649bc925659451195ba435e9446`，HEAD `572f673fac35421ba259ad7d90bd52814f874935`。两轮比赛内核分别逐字节一致，RV64 SHA256 `021de8fc6609c50b60f1c38908d7f628691c283cb61332335e7d935885116dbe`，LA64 SHA256 `e097c0a8cf8ea7bd1395e2b106c4b93d95f3d56e8f97465bf85f67d357f3aed8`。本地完成 29 项脚本回归、Rust 格式及 RV64 探针严格编译。

| 原 ELF | 基线 musl / glibc | 最终 musl / glibc |
|---|---|---|
| `truncate02` | 各退出 1，2 TFAIL | 各退出 0，2 TPASS |
| `truncate02_64` | 各退出 1，2 TFAIL | 各退出 0，2 TPASS |
| `ftruncate01` | 各退出 0，2 TPASS | 各退出 0，2 TPASS |
| `ftruncate01_64` | 各退出 0，2 TPASS | 各退出 0，2 TPASS |

全量 LTP、整盘 basic 和比赛平台未执行。本阶段未触及 `wait403`、`pipe13`、LA NX XFAIL 及原盘缺 `/dev/vda2` 的限制。

## 提交草案

```text
feat(fs): support pathname truncate on writable nodes

Resolve the pathname using the existing cwd rules and resize the selected
node through the VFS. Preserve open cursors and the backend's readonly,
quota, mapping, and failure behavior.

Verified both architectures with fd-check (run.zKqSDZXq) and the original
LA truncate-base profile (run.y4OZa5UH). All eight original ELFs exited 0
with 16 TPASS. Full LTP and contest platform scoring were not exercised.

Codex analyzed the baseline, implemented and reviewed the file dispatch,
extended the probe, ran verification, and wrote the stage documentation.
```
