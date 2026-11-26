# 2026-11-25 RAMFS 文件预分配

## 基线与实现

原 LA `pre-20250615` 盘选择 `fallocate01`、`fallocate02`、`truncate02`、`ftruncate01`，musl/glibc 各四项，每项 15 s。基线 `run.7wH5OI4K` 两套 libc 的四个 fallocate ELF 均因未支持调用 47 退出 32，合计 8 TCONF。两个截断对照在两套 libc 均退出 0，合计 8 TPASS。`fallocate03` 预先写到 36 个 4 KiB 块，超出现有 128 KiB 单文件上限。`04–06` 涉及挂载设备、打孔或搬移范围。它们未列入本小批。

RV64/LA64 共用 [fallocate 系统调用分流](../../kernel/src/file.rs)，先确认 FD、正区间和模式，再核对写权限、文件类型和结束位置溢出。接受 mode 0 与 `FALLOC_FL_KEEP_SIZE`。VFS 将分配交给实际拥有节点的 RAMFS。普通模式扩展到原 EOF 与区间终点中的较大者，保留原字节，新增可见字节填零。KEEP_SIZE 真实分配并计入配额，保持 EOF、字节和 FD 游标。

RAMFS 使用有界的连续前缀存储，所以向较远偏移预分配会为前方间隙也付出容量。RAMFS 的配额按内存计量，`stat.st_blocks` 仍沿用现有 RAMFS 无磁盘扇区的约定。分配先建立候选缓冲，成功后才替换旧数据、更新配额及显式预留边界。缩短文件会裁剪显式预留边界。打开描述、映射和断开链接的文件保留同一 inode，最后引用释放实际容量。

[共享映射](../../kernel/src/fs/ramfs.rs) 将预留范围按页向上取整并一并计费。页表只得到与逻辑文件范围相交的页，预留的 EOF 后整页仍不可访问。最后映射租约释放后，可向已预留的规范页原地增长并清零新暴露字节，包括部分尾页曾被写入的字节。活跃共享映射下会改变 EOF 或替换后端的操作继续返回 `EBUSY`。没有新 unsafe 或 trap 路径。只读后端保持原策略，稀疏存储、打孔、块设备分配与持久性未纳入。

## 服务器验证

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，nightly-2025-05-20、QEMU 10.0.2、8 CPU / 16 GiB，guest 1 GiB / SMP 1。四轮任务和证据取回均退出 0。基线的真实 ELF 退出状态和 TCONF 单列。

- `bash scripts/remote.sh fd-check`（`run.4QLso28f`）通过 fmt、305 个宿主测试、默认和比赛配置四组 Clippy、RV64/LA64 FD 探针及双构建。探针验证两种分配模式、EOF、实际字节、游标和错误路径。宿主反例核对 `ENOSPC` 回滚、KEEP_SIZE 缓冲到页转换、EOF 可见性、尾页清零和最后引用回收。双架构串口在 `logs/remote/run.4QLso28f/logs/fd-probe.hke5wZ3O/{riscv64,loongarch64}/serial.log`。
- `bash scripts/remote.sh ltp-la-fallocate-base run.RDUEbjw6` 基线 `run.7wH5OI4K`，源码 SHA256 `743b01611f00b0ec5f19054b86f395e645894472f3098b7e3695d526022c179e`。最终同批 `run.vfAr0ZVd` 八个 ELF 均退出 0，32 TPASS，未支持调用、超时、TFAIL、TBROK 和 TCONF 均为 0。两轮 release ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，原压缩盘 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`，八个原 ELF 指纹逐项相同。两轮各自的只读子集盘在执行前后哈希相同，资源均平衡。逐项明细和输入指纹位于 `logs/remote/run.7wH5OI4K/logs/ltp-probe.SUEOTFSs/` 和 `logs/remote/run.vfAr0ZVd/logs/ltp-probe.wvmKKTrZ/`。
- `bash scripts/remote.sh shared-probe`（`run.DBck95GZ`）通过既有 RV64 RAM 文件共享映射、VM、用户态与进程回归及双构建。日志见 `logs/remote/run.DBck95GZ/logs/` 与同目录下 `task.log`。
- 三轮最终验证同用未提交源码归档 SHA256 `2432a806d141d9298619d74ddaf1fd53cda09ddbddb212aacac7f20832d965b9`，HEAD `572f673fac35421ba259ad7d90bd52814f874935`。比赛产物逐字节一致，RV64 SHA256 `acdfe3aee898ed041bacdbe8e880c8d2cb841526f7cc3b057719dbcb60d743cb`，LA64 SHA256 `c389c900e3b585548c98ed66824240153ff4dba9a2d4c3a7a7c6fa2bbc864d92`。本地 Rust 定向单测、29 项脚本回归和 RV64 探针严格编译通过。

| 原 ELF | 基线 musl / glibc | 最终 musl 退出 / TPASS | 最终 glibc 退出 / TPASS |
|---|---|---:|---:|
| `fallocate01` | 各退出 32，2 TCONF | 0 / 4 | 0 / 4 |
| `fallocate02` | 各退出 32，2 TCONF | 0 / 8 | 0 / 8 |
| `truncate02` | 各退出 0，2 TPASS | 0 / 2 | 0 / 2 |
| `ftruncate01` | 各退出 0，2 TPASS | 0 / 2 | 0 / 2 |

本轮证据限于定向回归及该原盘小批。全量 LTP、整盘 basic 和比赛平台未执行。`wait403`、`pipe13`、LA NX XFAIL 与原盘缺 `/dev/vda2` 保留。

## 提交草案

```text
feat(fs): reserve RAM file space with fallocate

Implement zero-mode allocation and KEEP_SIZE for writable RAM nodes.
Charge storage independently from EOF and retain explicit reservations
through canonical page conversion and teardown.

Verified fd-check (run.4QLso28f), the original LA fallocate-base
profile (run.vfAr0ZVd, eight exit 0 and 32 TPASS), and shared-probe
(run.DBck95GZ). Allocation is dense, and other range modes remain outside
this implementation.

Codex investigated the source and baseline, designed and implemented the
backend and syscall changes, extended tests, and verified the evidence.
```
