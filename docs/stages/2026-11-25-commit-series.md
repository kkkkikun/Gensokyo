# 2026-11-25 交接改动的提交整理

按用户本轮授权，将已有的工作区改动整理为 13 个功能提交。先比对交接锚点的 200 个文件指纹，再从服务器取回原始源码归档并逐个核对 SHA256。功能代码、配置、探针与脚本按检查点累积，阶段设计和验证记录随对应功能提交。根目录的空文件 `72` 和 `73` 保留在工作区，未纳入本次提交。

每个功能提交在独立的 WSL 源码树用 pinned nightly-2025-05-20 运行 `make check`，执行默认和 `contest` 的 RV64、LA64 Clippy，并构建两份比赛内核。另用下表的归档对应服务器运行证据，原始 QEMU、LTP 和离线 basic 记录仍以各阶段页为准。

试拆的 LA64 用户态中间树通过 286 项宿主及默认双架构 Clippy，但 LA64 `contest` 暴露尚未接入的 CPU 记账和 startup entropy 死代码。将用户态、PCI 启动与标量浮点收口到同一个可构建的提交。失败验证留在 `logs/commit-series-1125/validation/02.log`。FCC C 探针末尾额外空行按原冻结快照保留。

| 提交 | 主题 | 宿主单测 | 服务器归档来源 |
|---|---|---:|---|
| `555851a4149f` | support vectored and positional file I/O | 283 | `run.49e15cf1` / `b8063e080cba` |
| `b49b5901d78f` | boot isolated disk userspace with scalar FP | 291 | `run.354d7b4b` / `fe4d1fc8213b` |
| `1a3399e4a99e` | stream interpreter segments on release disk boots | 293 | `run.DyDxEJ3X` / `df8d49a2e24b` |
| `027e6bd9810a` | mount a disk-backed FAT32 volume by partition | 293 | `run.acoXB2xA` / `f5f3d27500d4` |
| `0cf383047806` | fit official LTP startup in the user page budget | 294 | `run.TkLE9UK1` / `0ab15d68e8b8` |
| `b166f5544571` | support interval alarms and mapped-file synchronization | 294 | `run.xyomrIft` / `8c4df4890b1d` |
| `181e542612af` | report wait4 usage and live proc process state | 296 | `run.SDrRTGvs` / `09d1f6baa5c4` |
| `e8bbd7aa7d0f` | support clock_nanosleep and LTP clock discovery | 297 | `run.AGKJCmBd` / `4c0393ef4863` |
| `897f0c4e6af7` | deliver SIGINT frames and interrupt clock sleeps | 298 | `run.Gs3oX967` / `fc6774e9fcd4` |
| `795b1cdc21cd` | share descriptor readiness between ppoll and pselect6 | 298 | `run.CHYQo0p4` / `f892b1a0ece1` |
| `20b78dec6be1` | report pipe capacity and readable bytes | 299 | `run.Ozt2fCJw` / `b75ffcf95f70` |
| `8af9a717f6b7` | support futex waits and caught SIGPIPE | 302 | `run.EQd0dtX4` / `948a27129d77` |
| `df97051187ad` | share anonymous mapping frames across fork | 304 | `run.zyMULZlj` / `6b51e92aaf60` |

所有功能文件的 Git 规范化内容均与接手时一致。服务器 QEMU/LTP 使用历史冻结归档。本次独立验证没有重新执行这些运行，也没有执行全量 LTP 或平台裁定。已知保留项包括 LA NX XFAIL、两套 wait403 的 tainted 提示、100 子进程 pipe13 的 VM 元数据堆限制和原盘缺 /dev/vda2 导致的两项 basic 失败。

本地验证日志在 `logs/commit-series-1125/validation/` 和 `logs/commit-series-1125/validation-late/`。阶段代码由记录所列工具参与实现或验证。Codex 本轮负责核对、拆分、独立构建与提交说明。
