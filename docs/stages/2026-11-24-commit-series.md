# 2026-11-24 提交整理记录

用户已授权按commit-plan执行提交，未授权push或平台提交。未改写既有历史，不倒填提交时间；源码工作区已保存，13个逻辑单元沿真实测试归档整理。

当前单元：13/13，`feat(task): account user and system CPU time for times`。

功能代码取自历史dirty归档 run.062bb344 / SHA256 651707faa7dd0a00de6aca2fa97f4878080b080731534ea6c2209f05b2a272d4；提交不倒填历史日期。

本次实际验证：make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all；日志 logs/commit-split/validation/13.log。

历史服务器运行证据只证明对应dirty归档；本次验证结果单列，不能冒充中间提交的官方评分。仅文档补充后不重复无关内核测试。所有阶段仍保留LA用户/PCI与已知NX XFAIL、剩余basic/LTP限制。

已完成的本序列提交：


本次独立验证环境：WSL Ubuntu-22.04，pinned nightly-2025-05-20；只重复构建/宿主与Clippy，不重复历史QEMU/官方盘/LTP。

| 单元 | 宿主/双架构门与构建 | 功能代码摘要SHA256 |
|---|---|---|
| 1 | make check (234 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all, optional ramfs-probe dependency checks on both targets | c11997812f6bba000c1bcd0985af59577688538a01e866b97c7f0f247e06519a |
| 2 | make check (249 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 7b9c2d66660a97d465d6caf283c3a0f70d56eb3e9c7327669554474693fdf1e5 |
| 3 | make check (254 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 95293c929655505156fa38f12ff55441a322f48ff7ef4a7b8d951f414d49e68a |
| 4 | make check (254 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 787a00d2f519e05b1a73d1d384395c62766f48a96ba64964e8cc5f92609bdedf |
| 5 | make check (257 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 6a1f35658dbf33c61f9ca7f48fa95c5da3e9c005102160e01de44c2401174382 |
| 6 | make check (258 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 85a38e6559a0ca7c4afd0493abfde5375b36939d046e45359bf0d01cf541d8b3 |
| 7 | make check (261 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 756b2f58d65b97a5d12b30e1f04be7c531ac62e59d54b7d114df61e9f63e3b1f |
| 8 | make check (266 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 97fca281204c31eef7f5df89212bb3c72e65a8a092f045bac431a579359bb06a |
| 9 | make check (266 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 5be4db3019bfffa88f6c811ab7360b54330df0e53d749691e5310ea6a016f50c |
| 10 | make check (271 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 21360bf0ce708503e20890e061d6c0a69f7583497914676ab586114705810843 |
| 11 | make check (275 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 4d113c574304468198720555421a85d357843a875f10fe500a87d8b2a9406ee5 |
| 12 | make check (279 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | d2297ccd07f40efd2f44947ad565b0c01c8673d1dfc6184617866c374cc56ed2 |
| 13 | make check (282 host tests, default RV/LA Clippy), contest RV/LA Clippy and make all | 2b02abfec101d566dfe84f5af8caf7b13d64ed98b7a594905ced5e83d09c6449 |

已提交hash（下列为当前单元之前的真实父提交）：

1. `ff7cae40877b` build(fs): vendor RAM filesystem reference components
2. `fc178dccba2b` feat(fs): add a bounded writable root namespace
3. `5199ba2f2357` feat(ipc): support pipes and resumable file waits
4. `eaff7fb16df4` feat(riscv64): preserve user floating-point contexts
5. `319a5f21183c` feat(abi): support dynamic libc process bootstrap
6. `65403c7b3380` feat(fs): retain file ownership and descriptor metadata
7. `94d8843fb270` feat(mm): share file-backed pages across fork
8. `3a22bb28c1fe` feat(task): manage process groups and supervised families
9. `1aa2f4076931` fix(elf): release image buffers before running process families
10. `5a9422d36d53` feat(random): implement bounded getrandom requests
11. `cc1588c73ed1` feat(task): enforce inherited NOFILE limits on descriptor allocation
12. `50158ceb5e9e` feat(task): replace process images transactionally on execve

第13个功能提交为`dbcc04eea6e55c6aae5a46e80be9c6bce389a0b1`；最终HEAD还包括下述权限收口提交（用git rev-parse HEAD查看），不把自身hash写入自身内容。全部13个中间树已各自完成宿主/双架构门与构建；工作区源代码保持原最终版本，补充包输入为上游原始Cargo.lock。未推送或提交平台。

## Linux执行位收口（第14个本地提交）

13个机制/依赖提交完成后，WSL Git最终核对发现8个已有Linux可执行位未被Windows内容快照/索引模式提取覆盖。保留这些现有模式，追加一个模式与记录提交，未修改脚本/内核内容，未amend或改写任何已完成历史。

- `scripts/abi-probe.sh`：100644 → 100755，blob内容不变。
- `scripts/check-nested-trap.py`：100644 → 100755，blob内容不变。
- `scripts/focused-user.sh`：100644 → 100755，blob内容不变。
- `scripts/official-check.py`：100644 → 100755，blob内容不变。
- `scripts/official-run.sh`：100644 → 100755，blob内容不变。
- `scripts/probe-user.sh`：100644 → 100755，blob内容不变。
- `vendor/zerocopy/cargo.sh`：100644 → 100755，blob内容不变。
- `vendor/zerocopy/generate-readme.sh`：100644 → 100755，blob内容不变。

本次校验：8个blob与父提交逐字节（Git文本规范化后）相同、实际文件执行位存在；6个shell入口bash -n、2个Python入口AST解析通过。权限/文档变更未重复无关内核测例；13个独立树的宿主/双架构门和历史服务器证据仍按上表区分。另以明确路径git add刷新纯换行规范化后的文档stat缓存，未把无内容变化制造成提交差异。

总计14个本地提交，原功能树与源码字节保持，额外纳入原始上游Cargo.lock及已有执行位。未push或提交平台。
