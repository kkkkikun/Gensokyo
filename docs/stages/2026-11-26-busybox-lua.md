# 2026-11-26 BusyBox/Lua 原盘启动与兼容复测（Phase 1b）

Phase 1a 经逐文件核对后本地提交为 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`。本阶段在同一工作树，以该 HEAD 加未提交源码为基线。启动目标是双架构、双 libc 的官方原始脚本，保留脚本自身逐条结果与原分组边界。

## 启动与实现

- `boot_plan::parse` 校验 `group-command` 的路径、工作目录、参数上限和预算。`disk_suite::run_plan` 将已验证命令交给 `run_batch`，`user_elf::RunOptions` 和共用向量布局写入 argv。原测试组的输出由脚本自己产生。
- 原盘根目录只有 `/musl` 和 `/glibc` 测试树等内容。每轮将 `/bin` 和 `/busybox` 只读绑定到当前 libc 的相应目录和文件。配置以该目录为 cwd，执行 `/<libc>/busybox sh /<libc>/{busybox,lua}_testcode.sh`。Lua 驱动无 shebang，它调用的 `./test.sh` 原样保留 `#!/bin/busybox sh`，经实际用户 `execve` 路径解析。
- `process::resolve_exec_image` 每级读取至多 256 字节，每个解释器重新校验 VFS 节点及权限。`exec::Input::redirect_script` 施加原 argc/env 边界，保留脚本拼写、尾部参数、环境、独立 `AT_EXECFN` 与旧映像失败回滚。限制四次重定向，超限返回 `ELOOP`。
- `SectorDevice::read_block` 将 4 KiB ext4 block 交给各架构的单个 VirtIO 请求。RV64 使用 legacy MMIO，LA64 使用 PCI transport。两路都在发布前检查整个扇区范围，DMA 暂存容量仍为一页且在超时后保留整个请求。MBR 和 FAT 扇区仍读 512 字节。
- `wait4` 接受 WUNTRACED/WCONTINUED 和 WNOHANG 组合，继续报告实际子进程退出。`utimensat` 更新可写 inode 的真实元数据。`renameat`/`renameat2` 复用 RAMFS 目录项，保存 inode、打开文件和已发布目录的身份，移动目录更新父引用并拒绝环。替换前完成名称与容量校验，旧目标仍由原句柄持有。

## 工具链和首轮证据

`bash scripts/remote.sh busybox-lua-baseline run.OUXVQt2c` 复用该服务器快照的原始 RV64/LA64 压缩文件硬链接。固定环境为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`、`nightly-2025-05-20`、QEMU 10.0.2、1 GiB、1 hart。每架构只解压一份临时原盘供两套 libc 串行使用，挂载 `readonly=on`，退出清理临时盘。每个命令 90 秒用户程序预算。

首轮 `run.bC4M9HGO` 归档 SHA-256 为 `352e5a607f212de48a0586a9fd5cea0198110fbb1b191592574d72cc11a1e48a`。四组 BusyBox 都超时。RV64 musl/glibc 分别打印 21/16 个 `success` 和 5/3 个 `fail`，两组 Lua 均打印 9 个 `success` 且退出 0。LA64 musl/glibc 日志分别出现 355/226 次 `waitpid: Invalid argument`，两组 Lua 各 9 个 `fail` 且退出 255。首轮任务 status 0 表示观测脚本完成并保存日志，四次 QEMU 正常关闭。串口与配置位于 `logs/remote/run.bC4M9HGO/logs/busybox-lua-{riscv64,loongarch64}.*`。

本地对照 `logs/busybox-lua-riscv64.LgJcJnoQ` 在合并块请求后，RV64 musl 运行全部 53 条 BusyBox 命令，累积请求从首轮截断时的 1,270,481 降到完整 BusyBox 时的 305,451。保留本地旧 QEMU `startup entropy ready=false` 负例，glibc 在用户态初始化故障，嵌套 exec 定向探针 `logs/exec-probe.yKcYOJhI` 因现有 AT_RANDOM 断言失败。glibc 与 exec 的正式结果以固定镜像为准。

## 定向修复后的同快照矩阵

`run.Io3yz2tC` 三项状态（任务、证据取回、最终）均为 0。未提交源码归档 SHA-256 `04bb80650b54578c650ec6b33eb30451583e406c32630a64328dfc7e2dd9b622`。四组使用各自的原始盘和相同启动参数，两组用户程序均退出 0，逐次帧与活任务对账通过，RAM 命名空间释放后堆对账通过。日志分别在 `logs/remote/run.Io3yz2tC/logs/busybox-lua-riscv64.iDqznXQr` 和 `logs/remote/run.Io3yz2tC/logs/busybox-lua-loongarch64.uG9vmEGr`。

| 架构 | libc | BusyBox 脚本成功记录 | Lua 脚本成功记录 | BusyBox / Lua 未支持 syscall 次数 |
| --- | --- | ---: | ---: | ---: |
| riscv64 | musl | 49/53 | 9/9 | 9 / 0 |
| riscv64 | glibc | 49/53 | 9/9 | 69 / 21 |
| loongarch64 | musl | 49/53 | 9/9 | 9 / 0 |
| loongarch64 | glibc | 49/53 | 9/9 | 70 / 21 |

四组 `touch test.txt`、`mv test_dir test` 和 `rmdir test` 均成功。LoongArch 两组的 `waitpid: Invalid argument` 消失。各组 BusyBox 仅余 `df`（`/proc/mounts`）、`dmesg`（`klogctl`）、`which ls`（搜索路径缺少 `ls` 独立入口）、`hwclock`（缺 RTC 设备节点）。glibc Lua 仍审计到各 21 次 78 号调用。表中结果按原脚本 `success` 行统计，Lua 驱动取解释器进程的退出状态，部分脚本的 Lua chunk 返回值没有转换成独立 POSIX 断言。

- 原盘 SHA-256 前后相同，RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`，LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`。两个远端证据包均无 4 GiB 原盘文件。
- 同快照 `make check` 通过 314 个宿主测试和默认双架构 Clippy。RV64 嵌套 shebang 探针 `exec-probe.e0pj7NAm` 覆盖多词可选参数、相对脚本名、原 AT_EXECFN、坏首行、缺解释器、ELOOP 与带等待选项的最终退出状态。`contest-boot.IEfYyHvx` 通过默认配置、双架构基础组、空盘/无盘及结束守恒。最后重建默认 `contest` 内核，RV64 `fbc4e4295b66332e6a19b6171805cd99401b1015c466233ffe223e0a814ba4b1`，LA64 `78c587c0a5090e11a6a0cb296fce95e1076344631648e5ed2261abb542b11e39`。
- 本地 `logs/phase1b-local-final.log` 的双架构 `contest,syscall-audit-detail`、`disk-suite`、`block-timeout` Clippy 和默认双构建通过。Python 回归 29/29。`logs/phase1b-local-block.log` 的 RV64 无盘、读扇区、DMA 预算和超时保留探针通过，结束后恢复默认构建。

## 后续范围

原盘使用验证计划运行，默认交付沿用既有 Basic/LTP 计划。`wait4` 当前只产生退出事件。`renameat2` 支持普通替换与 `RENAME_NOREPLACE`，改名后依赖旧路径的 cwd/dirfd 仍受路径身份复核限制。RAMFS 文件载荷迁移至 FramePool 仍待独立推进，本批原盘测试未触及现有文件载荷配额。矩阵为离线原盘运行证据。
