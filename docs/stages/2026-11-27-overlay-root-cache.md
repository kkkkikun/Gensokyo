# 2026-11-27 Phase 3j `RootOverlay` 下层根缓存与 `lmbench` 路径查找优化

## 问题与定位

Phase 3i 本地试跑 RV64 `lmbench-probe.sh ... suite`（`logs/lmbench-riscv64.AKhjl9IU`）时，仅完成前 7 项便触发 240 s 预算，其中位于 RAMFS 的 `/var/tmp/lmbench` 在 `lat_syscall stat` 与 `lat_syscall open` 中测得 `2508.67 µs` / `2656.43 µs`，并产生 **77,705 次** VirtIO 块读请求。同时复核了 Phase 3f 远端 `run.S8NipMjR` 中 `lat_proc shell` 打印 `sh: /tmp/hello: not found` 的原因：

1. **`RootOverlay::lookup` 重复读取下层根 inode**：`kernel/src/fs/overlay.rs` 每次 `lookup` 都在入口调用 `self.lower.lookup(b"/")?`，并在首个分量通过 `self.shadow(current)?` 再次调用 `self.lower.metadata(current)?`。`ReadOnlyVolume` 每次调用都从无缓存的 VirtIO 块设备重读 ext4 组描述符与根 inode（2 号），导致即便是纯 RAMFS 路径（`/var/tmp/...`、`/tmp/...`）每次 `stat`/`open` 也会触发多次同步块读。
2. **`/musl/hello` 现象核实**：只读检查官方 pre-20250615 原盘 `debugfs -R 'cat /musl/hello'` 确认其内容为 51 字节的 `/code/lmbench_src/bin/build/lmbench_all hello "$@"`（上游构建残留脚本），`lat_proc shell` 本身仍正常输出 `Process fork+/bin/sh -c` 时延；该文件为原盘自带资产，不作任何篡改或特判。

## 设计与实现

- **`kernel/src/fs/overlay.rs`**：
  - 在 `RootOverlay<'a>` 内新增 `lower_root: Option<(Node, (u64, u64))>` 字段，借用期内首次访问 `/` 时调用 `self.lower.lookup(b"/")` 与 `self.lower.metadata(&root)` 并缓存 `(Node, (dev, inode))`；由于 `RootOverlay` 持有对只读下层树的独占借用且永不修改下层根，借用期内根身份不变，无额外堆分配。
  - 新增 `shadow_for_key(key)`；在 `shadow(node)` 入口增加 `if self.state.shadows.is_empty() { return Ok(None); }` 短路；在 `lookup` 首个分量（`stack.len() == 1`）直接用缓存的 `root_key` 查 shadow，进入 RAMFS 目录后后续分量全走 `self.own(current)`，实现 RAMFS 路径查表 **0 次下层磁盘读取**。
  - 新增宿主单测 `ramfs_paths_under_root_do_not_re_read_lower_root`（使用 `CountingLower` 包装 `MemoryVolume`），验证 10 次连续 `lookup("/var/tmp/lmbench") + metadata` 仅触发 `lower.lookups == 1`、`lower.metadatas == 1`。

## 本地验证证据

被测源码为 `HEAD = a9d6fca` 加 Phase 3f–3j 未提交工作树（暂存区为空）。环境：Rust `nightly-2025-05-20`，本地 QEMU `9.2.1`（`QEMU_CONTEST_DEVICES=0`），单 hart、1 GiB 内存，只读 pre-20250615 原盘。

- **静态检查与单测**：`make check`（`fmt`、339 项宿主单测、双架构默认 Clippy）与双架构离线 `contest` Clippy（`-D warnings`）全部通过。
- **RV64 Overlay 持久性探针**：`QEMU_CONTEST_DEVICES=0 bash scripts/persistent-probe.sh` 通过（`PERSISTENT USER PROBE OK`，`logs/persistent-probe.q0fKE7DU`），验证跨程序/跨组字节与 inode 身份、下层只读及根命名空间堆回收。
- **RV64 原盘 `lmbench-probe.sh ... suite` 前后对照**（同机 QEMU 9.2.1、240 s 组预算）：

| 指标（RV64 musl） | Phase 3i 优化前（`logs/lmbench-riscv64.AKhjl9IU`） | Phase 3j 优化后（`logs/lmbench-riscv64.eC8fMN8b`） | 变化 |
| --- | ---: | ---: | --- |
| `Simple stat`（`/var/tmp/lmbench`） | 2508.67 µs | 106.99 µs | **23.4× 提速** |
| `Simple open/close`（`/var/tmp/lmbench`） | 2656.43 µs | 174.27 µs | **15.2× 提速** |
| VirtIO 块设备请求总数 | 77,705 | 7,702 | **10.1× 降幅** |

RV64 glibc 同跑测得 `Simple stat: 134.31 µs`、`Simple open/close: 173.22 µs`，并推进至第 9 项 `Signal handler overhead: 78.00 µs`（优化前为 5 项），两组的 `unsupported=0`、原盘前后哈希一致、帧与根堆均 `balanced=true`。已运行 `make all` 恢复默认构建产物：
- `kernel-rv` SHA-256：`3305f0fa5d9b7084eefbec6a7c5eaecc2bb3cb3e7ba5927f924d2406cc25ef39`
- `kernel-la` SHA-256：`2d2868f35358bf26c76d0154fb142198fff66f4a61aad4d6bac77dbb1c01f0ea`

## 边界与后续

- 本机 QEMU 9.2.1 吞吐约为远端服务器 QEMU 10.0.2 的 ~40%（`620k–828k` vs `1.86M` 次上下文恢复 / 240 s），因此本机 240 s `suite` 仍受限于单次 `UserEvent::File` 切换根页表（~70 µs）及 `lmbench` 长校准循环；远端 `run.S8NipMjR` 优化前已在 240 s 到达 `lat_ctx`，叠加 Phase 3i（256 FD / 128 进程）与 Phase 3j（消除 ~70,000 次冗余块读）后具备在远端单次预算内收口整套 `lmbench_testcode.sh` 的条件。
- 本轮未执行远端上传（沿用审批边界），未执行 `git add`、`git commit` 或 `git push`。
