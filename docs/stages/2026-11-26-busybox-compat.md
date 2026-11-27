# 2026-11-26 BusyBox 原盘最后四项兼容

以 `67a6aff` 加未提交 Phase 1b 和已验证的 RAMFS 帧后端为基础。`run.Io3yz2tC` 四组 BusyBox 均为 49/53。每组残留相同的四条失败，串口分别出现 `/proc/mounts` 缺失、`klogctl` 未实现和 `/dev/misc/rtc` 查找失败。`which ls` 退出非零，原盘目录含 `busybox` ELF，原始根无 `/bin`。

| 命令 | 入口与关键行为 |
| --- | --- |
| `df` | `FileSystem::visit_mounts` 提供实际下层 ext4、显式 RAM 挂载、VFAT 和内核挂载视图。`ReadOnlyProc` 按偏移生成 `/proc/mounts`，对空格、制表、换行和反斜杠执行挂载表转义。实际总量经现有 `statfs` 读取。 |
| `dmesg` | console 保留 16 KiB 内核日志环。Linux LP64 `syslog(116)` 提供 `READ_ALL` 和 `SIZE_BUFFER`，按长度验证用户缓冲。普通用户串口写沿原直接路径，避免进入内核日志环。 |
| `which ls` | 原盘验证计划在 `/bin/ls` 绑定当前 libc 的真实 BusyBox 文件。BusyBox 自己查找 PATH 和执行权限。绑定可用于以 `ls` 为 argv[0] 的正常 applet 调用，原盘字节不改。 |
| `hwclock` | RV64 由 DTB 校验 Goldfish RTC 窗口，低位纳秒读取锁存高位。LA64 用 QEMU virt LS7A 固定窗口，保留控制寄存器其他位并打开 TOY/振荡器，读取日历时核对跨年稳定性。两者均在高地址映射一页不可执行、用户不可访问的 MMIO。VFS 发布真实可用的 `/dev/rtc0` 字符节点，`RTC_RD_TIME` 写出九个 LP64 Linux ABI 的 `int` 字段。 |

原盘验证仍按架构及 libc 分四次引导。启动脚本复用服务器 `run.OUXVQt2c` 中已有压缩资产的硬链接，每架构临时解压一次并在退出时清理，QEMU 使用 `readonly=on`。默认交付计划继续运行既有 Basic/LTP，原盘验证计划在快照内生成和恢复。

RTC 功能范围为读取 QEMU virt 的硬件日历。用户 RTC 写入、闹钟和 IRQ 通知留待后续，既有 `clock_gettime` / `gettimeofday` 仍采用 boot-relative 软件时钟。`syslog` 限于读取历史与容量。资料与寄存器来源见[参考资料](../references.md)。

## 首轮复测发现 `df` 空输出

`run.bPsYMURf`（未提交归档 `b1e67e503666e852147835dd20ae25ec5246aef3c31a96bf02c61fb2b0ba816b`）四组原脚本都把四项记为 success。逐行检查确认两架构 `hwclock` 输出了 2026 年的实际日历，`dmesg` 读取了内核引导日志，`which ls` 输出 `/bin/ls`。但 `df` 只有表头。`read` 先依据文件元数据的 `size` 限制范围，新挂载表的元数据默认长度为零，因此从未进入生成器。修正为同一挂载表生成路径计算实时长度，并按实际块源发布 `/dev/vda` 或 `/dev/vda1`。原盘脚本在 `df` 退出成功时额外要求根卷容量行。

## 最终冻结复测

`bash scripts/remote.sh busybox-lua-baseline run.OUXVQt2c` 完成 `run.wdQm3pvG`，任务、取回和总状态均为 0。未提交源码归档 `1e56cf49eb15cf291b6366c0816dbf8ba4c51b82f94f73995b6fecdcf823f563`，固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`nightly-2025-05-20`，QEMU 10.0.2，1 GiB、单 hart。

| 架构 | libc | BusyBox | Lua | BusyBox / Lua 未支持 syscall 次数 |
| --- | --- | ---: | ---: | ---: |
| riscv64 | musl | 53/53 | 9/9 | 7 / 0 |
| riscv64 | glibc | 53/53 | 9/9 | 67 / 21 |
| loongarch64 | musl | 53/53 | 9/9 | 7 / 0 |
| loongarch64 | glibc | 53/53 | 9/9 | 68 / 21 |

使用 `dumpe2fs -h` 只读核对原盘根卷。`df` 四组均输出 `/dev/vda`，RV64 根卷总量/已用为 `4194304/3251184` KiB，LA64 为 `4194304/3508836` KiB，均与原盘超级块一致。现有只读接口的可分配量为 0。四组 `dmesg` 有内核记录，`which ls` 输出 `/bin/ls`，`hwclock` 输出原始硬件日历（串口样本为 2026-11-26）。脚本本身只按退出码计数，glibc BusyBox `free` 显示异常内存数值的既有现象仍保留，见首轮和终轮对应串口。

- 两架构只读原盘 SHA-256 与先前矩阵一致，RV64 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`，LA64 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`。四组两条运行路径都退出 0，任务、空闲帧加 RAMFS 持有帧、卸载后实际空闲帧与堆对账均通过。证据包不含 4 GiB 原盘。
- 316 项宿主测试、默认双架构 Clippy、嵌套 shebang `exec-probe.L8auISSo`、双架构默认启动 `contest-boot.1qTAh1iF` 和 `vfat-mount.LumZhll4` 通过。恢复默认产物 SHA-256 为 RV64 `a0066a90960bb4fcc603bf2b8aad875430f2477cb5c45c8f36c06d57548e7a7a`、LA64 `90cd15532cda9f3d6f2f8e0e04fbf2c545fc3b99cfa34a69a2f15dbfcf207e63`。本地 29 项 Python 回归通过。
- 串口在 `logs/remote/run.wdQm3pvG/logs/busybox-lua-riscv64.1Z3LXons/` 和 `logs/remote/run.wdQm3pvG/logs/busybox-lua-loongarch64.lGhZ40F2/`，逐组索引为 `logs/handoff-2026-11-26-ramfs-busybox.json`。
