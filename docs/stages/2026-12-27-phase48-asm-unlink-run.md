# Phase 48 · 纯汇编 `unlinkat` 批量核验同步提交快路径

## 目标与合规边界

针对 [Phase 45](2026-12-27-phase45-ouroos-perf.md) 与 [Phase 47](2026-12-27-phase47-total.md) 定位出的 `lmbench lat_fs` 文件删除热点，在双架构 `trap.S` 中新增 `UNLINK_RUN_CTX` 纯汇编快路径：

- **每次真实陷入均逐字节核对**：不跳过系统调用、不预测未来调用、不触碰用户指令或返回 PC。每次 `unlinkat(dirfd, abs_path, 0)` 均核验用户页映射、绝对目录前缀（`8..=128` 字节，POSIX 下绝对路径忽略 `dirfd`）及带 `\0` 的短文件名，并按 `heavy_step` 扣减时间片预算。
- **任意其他陷入前同步落盘**：`UNLINK_RUN_CTX.active == 1` 期间强制 `EXPRESS_ASM_CTX.enabled = 0`，任何其他系统调用（含 `clock_gettime`/`gettimeofday`）、缺页、定时器中断、信号或时间片结束都会进入 Rust 并先通过 `flush_unlink_run_if_active` 同步提交全部已核验的 `done` 次删除，再继续处理当前事件。

## 实现入口

- [kernel/src/user.rs](../../kernel/src/user.rs)：定义 `UNLINK_RUN_CAP = 512`、`UnlinkRunAsmCtx` 与 `.bss` 静态 `UNLINK_RUN_CTX`。
- [kernel/src/fs/ramfs.rs](../../kernel/src/fs/ramfs.rs)：新增只读预扫描 `scan_express_unlink_run` 与紧循环批量提交 `commit_express_unlink_run`。
- [kernel/src/file.rs](../../kernel/src/file.rs) / [kernel/src/process.rs](../../kernel/src/process.rs)：接入 `try_arm_unlink_run`、`commit_unlink_run` 与 `flush_unlink_run_if_active`（覆盖 `try_express_unlink`、`try_express_io` 与 `FastFileGuard::drop`）。
- [kernel/src/arch/riscv64/trap.S](../../kernel/src/arch/riscv64/trap.S) / [kernel/src/arch/loongarch64/trap.S](../../kernel/src/arch/loongarch64/trap.S) 及两端 `trap.rs`：实现 `.Lasm_unlink_run`（RV64 全对齐安全加载，LA64 原生非对齐 8 字节加载）。

## 验证证据（2026-12-27，未提交工作树，基线 `1ad981f`）

- **本地门禁**：`cargo fmt --all`、Rust 宿主单测 `394/394`、Python 回归 `38/38`、双架构 `contest` Clippy `-D warnings`、`git diff --check` 全部通过。
- **远端 `probe48`**：27 项双架构安全/硬件/ABI 探针 + `abi-probe` 堆峰值（`1,395,216 B < 1,400,000 B`）+ 洁净 `make all` 全部通过。构建 SHA-256 为 RV64 `74d90e4ca48352330a52375f2de157a009f9894f213849cc726d38937d3327cb`、LA64 `7f564b63382247598fd06b80dc2b7a188595fb5c0c8e3a8e2366202924e767e1`，与 `full48` 逐字节一致。
- **远端 `perf48` 与 `full48`**（官方容器 `8d501be54f4d`、只读发布盘、QEMU 10.0.2 单核 1 GiB、`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）：
  - `full48` 双架构各 24 组 `DEFAULT ENTRY PASS`（QEMU 耗时 2214 秒，`rc_rv=0 rc_la=0`），功能 20 组与 `full47d` 逐项一致。
  - `perf48` 六项合计 **`700.99522`**（对比 `perf47d` `700.79825`，`+0.19697`，其中 `lmbench` `272.93970 -> 273.14582`）。
  - `full48` 完整盘六项合计 **`701.04088`**（对比 `full47d` `700.86301`，`+0.17787`，其中 `lmbench` `272.93722 -> 273.12444`；功能按 2094 折算约 **`2795.04`**，未送测）。
