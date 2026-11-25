# 匿名管道容量查询与可读字节探测（`F_GETPIPE_SZ` / `FIONREAD`）

RV64 与 LA64 共用 [pipe.rs](../../kernel/src/pipe.rs) 中的固定容量匿名环形缓冲（`CAPACITY = 4096` 字节）及 [file.rs](../../kernel/src/file.rs) 中的 `fcntl(25)` / `ioctl(29)` 分发，为原 LTP 管道测量用例（如 `pipe12`）及常规非阻塞字节可用性检测提供真实语义。

## 接口与语义

- **管道观测辅助方法**（[pipe.rs](../../kernel/src/pipe.rs)）：在 `Endpoint` 上公开只读查询 `capacity(&self) -> usize`（返回 `CAPACITY = 4096`）与 `readable_bytes(&self) -> usize`（返回 `self.shared.ring.borrow().length` 实际排队未读字节数，跨环形缓冲回绕保持准确，且在读/写两端均可查询）。
- **`fcntl(fd, F_GETPIPE_SZ)`**（[file.rs](../../kernel/src/file.rs)）：常量 `F_GETPIPE_SZ: i32 = 1032` 对照 Linux `<linux/fcntl.h>`（`F_LINUX_SPECIFIC_BASE + 8`）。当 `fd` 指向 `Target::Pipe`（读端或写端）时返回 `pipe.capacity() as i64`；当 `fd` 为普通文件、目录或输入/输出流等非管道描述符时返回 `-9`（`-EBADF`，与 Linux `fs/pipe.c` `pipe_fcntl()` 一致，无效 `fd` 亦返回 `-EBADF`）。暂不支持动态扩容的 `F_SETPIPE_SZ`（`1031`）继续返回 `-95`（`-EOPNOTSUPP`）。
- **`ioctl(fd, FIONREAD, argp)`**（[file.rs](../../kernel/src/file.rs)）：常量 `FIONREAD: u32 = 0x541B` 对照 `<asm-generic/ioctls.h>`，按 `(a[1] as u32) == FIONREAD` 匹配以忽略高 32 位符号扩展杂散位。仅对 `Target::Pipe`（读端与写端均可）生效：先以 4 字节小端 `i32` 写入前 `check_writable` ＋ `copy_to_user` 验证用户指针，空指针、无效地址或只读映射页均原子返回 `-14`（`-EFAULT`）。非管道 FD（常规节点、`Input`、`Output`）及其他 ioctl 命令均先返回 `-25`（`-ENOTTY`），不对非管道描述符触碰 `a[2]`；不存在的 `fd` 先返回 `-9`（`-EBADF`）。

## 运行脚本临时目录自动清理

- 同步为 [ltp-probe.sh](../../scripts/ltp-probe.sh)、[platform-probe.sh](../../scripts/platform-probe.sh) 与 [platform-inspect.sh](../../scripts/platform-inspect.sh) 增加 `EXIT` 清理 trap，在 `report-*.py` 提取与核验日志后立即清理 `tests-artifacts/{ltp-runtime.*,platform-runtime.*}` 临时目录，避免容器内 root 权限生成的 ~4 GiB 临时解包磁盘映像遗留耗尽远端服务器空间；不触及只读压缩原盘 `official-*.img.xz` 与既定历史日志。

## 双架构一致性与当前边界

- RV64 与 LA64 使用完全一致的管道与文件分发实现，已通过宿主回绕单元测试及双架构 [proc-stat.c](../../tests/user/proc-stat.c) 边界正反例（含读/写双端、空/半读/`dup`/满载/EOF/跨尾回绕、`O_NONBLOCK` 4096 B `EAGAIN` vs 4097 B 非原子填充、以及 null/`1`/只读 `mmap` 页 `EFAULT`）和 LA 原盘 `pipe03`/`09`/`12` 验证。
- 本阶段不实现 `F_SETPIPE_SZ` 动态调容（保留 `-EOPNOTSUPP`）、不扩展非常规流的 `FIONREAD`，命名 FIFO（`mkfifo`）亦不在本轮范围内。
