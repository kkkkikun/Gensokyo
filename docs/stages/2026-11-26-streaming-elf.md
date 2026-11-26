# 2026-11-26 流式主 ELF 加载与 8 MiB 启动页预算（Phase 1a）

## 1. 问题定位：官方原盘 `busybox` 与 `lua` 只读盘点

为按路线推进 Phase 1（`busybox` & `lua`），在 `HEAD = 4711bb3ad955d564aefa0e2b1e7e58f7d46a2898` 只读核对 `logs/candidate-2026-11-26.RLEd2DuW/protocol/sdcard-rv.img` 与 `sdcard-la.img` 的脚本和二进制布局（原盘字节未修改）：

- **测试脚本协议**：
  - `/musl/busybox_testcode.sh` 与 `/glibc/busybox_testcode.sh` 通过 `#!/busybox sh` 执行 `./busybox cat ./busybox_cmd.txt | while read line`，逐条 `eval "./busybox $line"`，覆盖 `ash -c`、`sh -c`、管道、`>`/`>>` 重定向、文件创建/读写/`stat`/`rm`/`cp`/`mkdir`/`mv`/`rmdir`/`grep`/`find`、`sleep`、后台 `&` + `kill $!` 与基础命令行工具，并用 `#### OS COMP TEST GROUP START/END busybox-{musl,glibc} ####` 包裹结果。
  - `/musl/lua_testcode.sh` 与 `/glibc/lua_testcode.sh` 调用 `./test.sh <script>.lua`（`#!/bin/busybox sh` 执行 `./lua $1`），覆盖 `date`/`file_io`/`max_min`/`random`/`remove`/`round_num`/`sin30`/`sort`/`strings` 9 个 `.lua` 用例。
- **二进制只读检查（`readelf -h -l -W` + `debugfs ex`）**：

| 二进制 | 类型 | 入口 | `PT_LOAD` 概览 | 文件大小 | ext4 extent 层级 |
| --- | --- | --- | --- | ---: | --- |
| RV64 `musl/busybox` | `ET_EXEC` | `0x10148` | `RX 0x151fac` + `RW 0x2390` | `1,387,560 B` (`~1.32 MiB`) | `Level 0/0`（1 条） |
| RV64 `glibc/busybox` | `ET_EXEC` | `0x105a0` | `RX 0x1a0935` + `RW 0xff30` | `1,745,480 B` (`~1.66 MiB`) | `Level 0/0`（1 条） |
| RV64 `musl/lua` | `ET_EXEC` | `0x10248` | `RX 0x4ab14` + `RW 0x1ab8` | `476,144 B` | `Level 0/0`（1 条） |
| RV64 `glibc/lua` | `ET_EXEC` | `0x1060c` | `RX 0xae824` + `RW 0xc400` | `880,992 B` | `Level 0/0`（1 条） |
| LA64 `musl/busybox` | `ET_EXEC` | `0x1201b640c` | `RX 0x1f7888` + `RW 0x1d50`（`align=0x4000`） | `2,065,912 B` (`~1.97 MiB`) | `Level 0/0`（1 条） |
| LA64 `glibc/busybox` | `ET_EXEC` | `0x1200004a4` | `RX 0x2bc9f6` + `RW 0x6ff80`（`align=0x4000`） | `3,303,008 B` (`~3.15 MiB`) | `Level 0/0`（1 条） |
| LA64 `musl/lua` | `ET_EXEC` | `0x120000254` | `RX 0x58888` + `RW 0x13a0`（`align=0x4000`） | `576,144 B` | `Level 0/0`（1 条） |
| LA64 `glibc/lua` | `ET_EXEC` | `0x12000059c` | `RX 0xe8d1b` + `RW 0x6bbf0`（`align=0x4000`） | `5,893,152 B` (`~5.62 MiB`) | `Level 0/0`（3 条） |

**直接阻塞定位**：
1. 此前 [disk_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_elf.rs) 与 [process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)（`execve`）在加载主程序时都会先分配整文件 `Vec<u8>` 到固定 `2 MiB` 内核堆，且硬限制 `MAX_PROGRAM_BYTES = 1 MiB`——即使 `la/glibc/lua`（`5.89 MiB`）与 4 个 `busybox`（`1.39–3.30 MiB`）都会被直接拒绝或触发堆 OOM。
2. 此前 [user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs) `MAX_STARTUP_PAGES` 仅 `256`（RV64）/ `288`（LA64），而 `la/glibc/busybox` 的可装载段达 `814` 页（加上 16 页初始栈共 `830` 页）。

---

## 2. Phase 1a 设计与实现（未提交增量）

基于已有 `parse_image_from`（曾为动态解释器设计）与单页 4 KiB 暂存页流式映射路径，消除主 ELF 整文件堆分配，使 `busybox`/`lua`/`execve` 在仅消耗 4 KiB 内核堆暂存的前提下装载至多 16 MiB 文件、8 MiB 初始用户页：

- **[user_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/user_elf.rs)**：
  - 新增 `pub const MAX_STREAMED_PROGRAM_BYTES: u64 = 16 * 1024 * 1024;`；传统 initrd 仍保留 `#[cfg(feature = "user-elf")] pub const MAX_PROGRAM_BYTES: usize = 1024 * 1024;`。
  - 将双架构 `MAX_STARTUP_PAGES` 统一提升至 `2048`（`8 MiB`：足额容纳 LA64 `glibc/busybox` `814` 页 + 动态解释器 + `16` 页栈，仍保留对畸形大段表的拒绝边界）。
  - 抽象 `pub(crate) enum ImageSource { #[cfg(feature = "user-elf")] Memory(Vec<u8>), File { node: crate::file::Node, file_len: u64 } }` 与统一 `SegmentSource::{Memory, File}` + `read_file_at(...)`，保持主映像与解释器两路错误信息边界明确；`prepare_image` 对主映像与后续可选解释器复用同一 `4 KiB` `scratch` 缓冲并在栈初始化前显式释放。
  - 提供 `#[cfg(feature = "disk-elf")] pub fn run_file(...)`，`run_bytes` 按 `#[cfg(feature = "user-elf")]` 仅服务 initrd 路径，确保全 feature 下 `-D warnings` 零死代码警告。
- **[disk_elf.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/disk_elf.rs)**：将 `MAX_PROGRAM_BYTES` 对齐至 `user_elf::MAX_STREAMED_PROGRAM_BYTES`，`run_path` 校验文件类型与大小后直接构造 `vfs::Node::Disk(node)` 调用 `user_elf::run_file(...)`，不再分配整文件 `Vec<u8>`；运行结束后保留 `"Gensokyo: disk elf: the program was read: ... byte(s), the device received ... request(s)"` 诊断以汇报真实设备请求数并兼容既有 `disk-elf`/`official-disk` 检查。
- **[process.rs](file:///w:/home/kikun/Competition/core/Gensokyo/kernel/src/process.rs)**：`execve` (`221`) 将原 `read_exec_image` 替换为仅验证路径/权限/大小的 `open_exec_image`，直接传 `ImageSource::File { node, file_len }` 给 `prepare_image`，在 `exec_load_error` 映射 `"image read failed" | "short image read" => -5` 与 `"no image memory" => -12`。
- **边界探针与大文件 `execve` 验证**：
  - [la-high-user-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/la-high-user-probe.sh)：将 LA64 高地址 ELF 上界探测从 `272`/`273` 页（`limit=288`）同步升级至 `2032`/`2033` 页（`limit=2048`，实测 8 MiB 地址窗分配与 `fork`，并验证 2049 页被干净拒绝）。
  - [exec-probe.sh](file:///w:/home/kikun/Competition/core/Gensokyo/scripts/exec-probe.sh)：将 `/exec_target` 零填充至 `1,310,720` 字节（`1.25 MiB` > 原 `1 MiB` 上限），实测 `execve` 流式加载跨过旧 1 MiB 墙并完成替换、回收。

---

## 3. 同一冻结快照串行验证结果

- **基线与状态**：`HEAD = 4711bb3ad955d564aefa0e2b1e7e58f7d46a2898`（`Worktree dirty: true`，**未提交**）。
- **固定环境**：`docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，`Restored vendor inputs: 0`，仅 1 轮先导失败 `run.E5Qfn2xY`（`user_elf.rs:420` `unused_assignments` Clippy，已立即修正）。
- **最终冻结源码归档 SHA256**：`ae3db6c8576851d9dc2b4982485029d0e340b912e47f7128a7df8280e11ae983`（以下 3 轮串行全通过均共用同一归档）：
  1. **`run.M4b3UWve`**（`bash scripts/remote.sh la-ltp-startup-check`，`Status: 0`）：`cargo fmt --check`、`310` 宿主单测、默认与 `contest` 双架构 Clippy、`la-high-user-probe.sh`（2048 页 `exited=0` ＋ `fork`、`2049` 页 `rejected=too many pages`、`4G` 碰撞 `rejected=segment not mapped`）、`la-user-probe.sh`（release/debug `user-probe` + `trap-nested` + `user-elf`）、`abi-probe.sh`（`elf_lifetime` 953 KB ELF 并发 36 子进程，流式装载后进入进程族前堆余量稳定维持 `before-family-free=2069424`、`heap peak-used=1099936` < `1.4M`）与 `make all` 全通过。
  2. **`run.bVtQAjeZ`**（`bash scripts/remote.sh exec-check`，`Status: 0`）：`310` 宿主单测、RV64/LA64 `contest` Clippy、`exec-probe.sh`（含 `1.25 MiB` `/exec_target` 流式 `execve`）、`nofile-probe`、`abi-probe`、`job-probe`、`fp-probe` 与 `make all` 全通过。
  3. **`run.ZdBj8OYs`**（`bash scripts/remote.sh watchdog-check`，`Status: 0`）：`310` 宿主单测、3 组 `disk-suite` / `disk-suite,user-probe` Clippy、`disk-suite.sh`、`regression.py --group core`（6/6 `user-elf` initrd）、`probe-user.sh` 与 `make all` 全通过。
- **跨三轮默认产物一致性**：
  - `kernel-rv` SHA256: `7617724aa2dcf0e120114cbc981e0889dd587a4a16239da8507d38236fe522fe`
  - `kernel-la` SHA256: `1dd2af1d66b5d6e83a92f8e8ad43fe5045fa35140c80aeb53c96ba9d6c1a3e66`
- **本地回归**：`bash -n scripts/{la-high-user-probe,exec-probe}.sh`、`python3 -m unittest discover -s tests/regression -v`（29/29 OK）。

---

## 4. 下一步（Phase 1b）与提交草案

- **Phase 1b 目标**：为 `boot-plan` / `RunOptions` 增加命令行参数支持及 `#!` 脚本解释器解析（或通过 `/musl/busybox sh /musl/busybox_testcode.sh` 启动真实原盘 `busybox` / `lua` 测例基线），收集真实缺口清单（如 `waitpid`/`pipe` 重定向、`dup2`、`getcwd`/`chdir`、`getdents64`、`mkdirat`/`unlinkat`/`renameat2`、以及 `RAMFS` 文件载荷向 `FramePool` 物理页迁移）。
- **Conventional Commit 草案（未暂存、未提交）**：
  - `feat(loader): stream main disk and execve ELFs with 4 KiB scratch and raise startup limit to 2048 pages`
