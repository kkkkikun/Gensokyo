# 2026-11-26 Phase 2d 接手核对与 `libctest` 原盘入口

## 接手范围

Antigravity 中断时，`docs/handoff.md` 最新条目仍停在 Phase 2c，但同一工作树已经包含未提交的 Phase 2d 虚存增量。基线提交为 `67a6aff41c8e77cb961b40c731bbc1d44df5802f`，`main` 比本地 `origin/main` 引用领先 4 笔，接手时暂存区为空。保留既有增量与测试盘。

## 虚存增量与原盘验证

`kernel/src/mm/user_vm.rs` 中，私有匿名 `PROT_NONE` 建立 `UserFrame::Reserved` 所有权记录，预约时不拿用户数据帧或安装硬件叶表项。此记录参与地址冲突和虚拟页预算，并在 fork 时保留预约属性。首次通过 `mprotect` 授权访问时，先准备清零的私有帧，再安装页表项并提交权限和帧所有权。`MAX_MAP_BYTES` 为 128 MiB，64/128 MiB 的无提示映射优先寻找 64 MiB 对齐位置，单地址空间页记录上限为 65536。普通可访问匿名映射仍分配数据帧，`PROT_NONE` 预约仍逐页消耗内核元数据。`disk-suite` 内核堆增至 16 MiB。此实现由 Antigravity 留在工作树，接手轮核对其入口与验证产物。

服务器容器为 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`。原盘为 pre-20250615 版本，guest 配置为单核、1 GiB、只读磁盘。以下五轮属于同一份未提交源码归档 `4782688b6ba9a49062cf16319724df268351054779bdc97c6a5900f23847c02b`，证据入口为 `logs/remote/<run>/run.txt`、`task.log` 及其 `logs/` 子目录。

| 运行 | 命令 | 已核对结果 |
| --- | --- | --- |
| `run.VaTEKC6t` | `bash scripts/remote.sh pthread-check` | 状态 0，329 宿主单测、双架构 pthread 探针及核心探针通过 |
| `run.jTM9C7o2` | `bash scripts/remote.sh vm-probe` | 状态 0，VM 探针通过 |
| `run.WNCbbPFI` | `bash scripts/remote.sh contest-check` | 状态 0，329 宿主单测、双架构 Clippy 与默认启动入口检查通过 |
| `run.T2Zs4YXM` | `bash scripts/remote.sh default-entry-check run.OUXVQt2c` | 状态 0，双架构各 8 组默认入口以及资源回收验收通过 |
| `run.3h2cdW1y` | `bash scripts/remote.sh libcbench-baseline run.OUXVQt2c` | 状态 0，RV64/LA64 的 musl/glibc 四组均打印 27 个不同子项，退出 0，未支持系统调用为 0，根堆与帧均平衡 |

以上五轮默认构建产物 SHA-256 逐字节一致。RV64 为 `d85bcfecf28518c00d559d815ce6d603548ade3cf28e1ba31a5e3fe61d49823c`，LA64 为 `94dc81f85d290876aa7e67ef6ab181ac81fdfa52fffbcf27f74c64877481b051`。这批结果覆盖原盘中双架构的两种 libc，官网成绩未复测。

`run.rTQdWzYR` 属于先导快照 `6e1ca1c09951a656c2eadfef4f4eb8069112d24cd0c36ed71be874c52bc8fc28`，328 项通过、1 项失败。`lazy_prot_none_reserves_zero_frames_and_promotes_on_mprotect` 的帧数断言实际值 14、期望 16。工作树中的通过版本在核对两页数据帧开销时额外计入新页表占用，定位入口为 `space.table_pages()`，保留了预约零帧、fork 回收及 OOM 回滚断言。

## `libctest` 启动计划

两张原盘经 `debugfs` 只读检查，`/musl/libctest_testcode.sh` 从当前目录调用 `./busybox` 及无 shebang 的 `./run-static.sh`、`./run-dynamic.sh`。后两个脚本分别有 107、110 条 `./runtest.exe -w`，入口由脚本交给 runner。RV64 动态入口的 `PT_INTERP` 为 `/lib/ld-musl-riscv64-sf.so.1`，LA64 为 `/lib64/ld-musl-loongarch-lp64d.so.1`。

- `run.UmP6KdaS` 启动了外层脚本。子脚本在 RV64 报 `not found`，在 LA64 报 `Exec format error`，两种入口的启动数均为 0。
- `run.AwPHeZH2` 在声明组前放置了组绑定。两架构均报 `invalid boot plan: line=8 binding requires a declared group`，任务状态 1。
- `run.eMEhAf0b` 调整了声明顺序，但第 10 行的组绑定超出全局和组共享的 8 条上限。两架构均报 `too many bindings for group`，任务状态 1，该轮归档为 `0796ff115ae829490d2bf214e20b23514943c593d0d6c037927d272cc5f96287`，默认内核哈希与前五轮一致。

- `run.PEDwrJds` 的归档为 `9cdfbbbb162b241eefa1546de690bb7a06011e5974032854b4820a2109d89ac6`。对照 `run.3h2cdW1y` 的归档，普通文件内容差异只有 `scripts/libctest-probe.sh`。将组绑定缩减到 `/bin/sh` 后，两架构均通过计划解析，随后报 `rejected=invalid file namespace`。源盘根没有 `/bin`，`ReadOnlyNamespace::new` 要求文件绑定父目录可解析。旧探针只看 QEMU 退出与关机标记，错误返回状态 0，实际启动 0 项。
- `run.qdoyUi9Z` 的归档为 `47c9fe139ef32b2938c000dc9707beadfa1d0cc54b89df4020e3a825545968c7`。同时绑定 `/bin` 与 `/bin/sh` 后，两架构均能启动外层脚本，子脚本依然分别报 `not found` 与 `Exec format error`，两种入口启动数为 0。新增的覆盖检查以任务状态 1 暴露了这次失败。

当前探针将原盘静态与动态脚本分别交给 BusyBox `sh` 解释，以 `/musl` 为工作目录，在同一次引导中使用两个独立进程族。两种脚本按原样读取，根盘只读挂载，并校验启动前后的 SHA-256。门禁要求两个组结束、107 个静态与 110 个动态用例的成对 START/END 以及正常关机。用例本身的 `FAIL` 会输出，仍可构成一份完整基线。此运行方式为诊断入口，原盘外层包装脚本的直接执行缺口待单独验证。

## 双架构原盘运行与日志复核

`bash scripts/remote.sh libctest-baseline run.OUXVQt2c` 运行 `run.M58nO42B`，未提交源码归档为 `5d5b46f2942dc98918fb3f7741a26acd529a1a3d1b81f6be3f75f5ede1c68f9f`。比对该归档与 `run.3h2cdW1y` 的普通文件内容，差异只在本阶段的文档和探针，内核源码相同。两份恢复后的默认内核与 `run.3h2cdW1y` 逐字节一致。

| 架构 | 静态 START/END | 动态 START/END | 静态/动态等待错误 | 静态/动态 FAIL |
| --- | ---: | ---: | ---: | ---: |
| RV64 | 107/107 | 110/110 | 107/110 | 39/46 |
| LA64 | 107/107 | 110/110 | 107/110 | 34/42 |

两边都没有 `Pass!` 行。每个用例都有 `sigtimedwait failed: Function not implemented`，许多报告以 `[signal Killed]` 结束。两个脚本在每台 guest 均返回 `Exited(1)`，QEMU 正常关机、根堆和物理帧平衡，原盘前后 SHA-256 相等。这些是 runner 的原始结果，目前不能计算有效通过率。

原始任务状态为 1。当时的覆盖检查要求每个用例都有 `Pass!`/`FAIL`，也只接受 `exited=0` 样式，因而把 runner 错误后的成对结束误判为采集不完整。修订后的探针通过匹配用例名核对两模式的 `START`/`END`，识别两种正常退组输出并额外统计等待错误。对 `run.M58nO42B` 的两份串口离线回放均通过覆盖检查。合成日志同时验证了零用例、少一条结束记录、少一个退组结果均返回 1。探针经 `bash -n scripts/libctest-probe.sh` 检查，本地 `python3 -B -m unittest discover -s tests/regression` 29 项通过。修订的是同一轮串口的解析器，远端原始状态留档。

## 下一步

先补 runner 依赖的 `rt_sigtimedwait(137)` 与子进程退出的 `SIGCHLD` 通知。当前 `Family::finish_process` 发布 zombie 并处理孤儿，`wake_waiters` 通过 `wait4` 完成回收，两处应继续保留独立的通知和回收生命周期。优先验证子进程先退出和后退出时的唤醒、零超时 `EAGAIN`，以及同步消费信号后 `wait4` 仍能回收该子进程，再复跑双架构原盘。
