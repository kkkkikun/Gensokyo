# 评测环境

## 当前官方评测环境实证（2026-12-26，Run 22 核实）

截至最新官网评测 **Run 22（`74aaec8`，总分 `2815.1168`，功能 `2094/2094` 全满分）**，已通过官方评测平台导出串口日志实证正式评测环境参数，并在本地/远端 128 核容器实现严格同构复现：

| 维度 | 正式评测平台实测参数（Run 22 串口核实） |
| --- | --- |
| **容器镜像** | `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`（Ubuntu 24.04，QEMU `10.0.2`，根目录 [Dockerfile](../Dockerfile) 保持一致） |
| **Rust 工具链** | `nightly-2025-05-20`（`rustc 1.89.0-nightly (60dabef95 2025-05-19)`），纯整数内核目标 `riscv64imac-unknown-none-elf` 与 `loongarch64-unknown-none-softfloat`，完全离线锁定构建 |
| **确定性时钟参数** | `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`（`500 MIPS` 确定性指令数时钟，1:1 真实硬件计数器） |
| **RV64 启动参数** | `qemu-system-riscv64 -machine virt -kernel kernel-rv -m 1G -nographic -smp 1 -bios default` + 主盘 `sdcard-rv.img`（`virtio-mmio-bus.0`）+ 辅助盘 `disk-rv.img`（`virtio-mmio-bus.1`）+ `virtio-net-device`；OpenSBI v1.5.1，内核动态自检启用 `zicboz-64`、`zbb`、`sstc` |
| **LA64 启动参数** | `qemu-system-loongarch64 -kernel kernel-la -m 1G -nographic -smp 1` + 主盘 `sdcard-la.img`（`virtio-blk-pci`）+ 辅助盘 `disk-la.img`（`virtio-blk-pci`）+ `virtio-net-pci`；内核动态自检启用 256 位 `lasx` |
| **离线代理校准** | 同镜像 `-icount shift=1` 远端容器验证与官网 4 项公式套件误差在 Run 21 为 `±0.036` 分以内、Run 22 总分预测 `~2814.9` vs 实测 `2815.12`（`+0.22` 分） |

> 以下保留 2026-11-11 至 2026-11-22 初期环境搭建与镜像核对原始记录，供溯源对照。

---

2026-11-22：截图仍指20260510；沿用下述已核对digest。run.e80629b3补RV 2GiB/smp2真实原盘：HART Count2/Boot HART0、66程序、两组各19通过，资源/磁盘完整，见[发布记录](stages/2026-11-22-publication.md)。默认开发仍smp1；QEMU_SMP仅为运行器参数，不宣称内核SMP；本届平台实际参数仍待官网日志确认。当前SSH目标与用户指定Xshell学校服务器会话hostname已只读比对相同，无连接细节入Git。

## 镜像来源

开发基线是 `zhouzhouyi/os-contest:20260510`。学校服务器直连 Docker Hub 被重置，可从教育平台仓库拉取：

```sh
docker pull docker.educg.net/cg/os-contest:20260510
```

2026-11-11 交叉核对的元数据：

| 项目 | 值 |
| --- | --- |
| Docker Hub manifest | `sha256:85dec949df7cef41fd03d30c6ad69f952204540e18d2c62bced9d2e262fef12d` |
| 教育平台 manifest | `sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58` |
| 两处一致的 config digest | `sha256:60e9bfa0ecdc6be93d9beb6b1d249f34163b08e32e97f090590a93a92e9357ac` |
| 平台 | `linux/amd64` |

两处 manifest 摘要不同，但 config 摘要一致，相同配置中包含相同的未压缩文件系统层摘要。已完成 Docker 下载与校验，并确认本地 RepoDigests 与教育平台 manifest 一致。不依靠日期标签本身判断内容相同，也不将教育平台镜像重新标记为已从 Docker Hub 拉取。此服务器的 Docker 29.8.2 在 inspect 的 Id 字段中返回 manifest 摘要，不能把该字段直接与 config digest 比较。

拉取时可使用教育平台 manifest digest 固定内容：

```sh
docker pull docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58
```

用户提供的 GitLab 地址是构建材料仓库，不是 `docker pull` 的直接地址：

- 构建材料：<https://gitlab.educg.net/wangmingjian/os-contest-2024-image>
- 该仓库 Dockerfile：<https://gitlab.educg.net/wangmingjian/os-contest-2024-image/-/blob/master/Dockerfile>
- Docker Hub 标签元数据：<https://hub.docker.com/v2/repositories/zhouzhouyi/os-contest/tags/20260510>

不需要先从 GitLab 下载全部工具链重建环境；其 master Dockerfile 也不代替预构建镜像的实际版本检查。

## 服务器使用约定

本地编辑与审查，服务器承担容器内构建和 QEMU 回归。连接使用个人 SSH 配置或本地参数，地址、私钥、密码和代理配置不提交至项目。

- 开发启动参数暂按 `-smp 1`，首次平台提交后核对正式参数。
- 单次构建初期限用 8 CPU、16 GiB 内存，按实际需求调整。
- 普通构建和 QEMU 不默认使用 `--privileged`。
- 多个测试实例使用独立可写磁盘副本，同一实例内按比赛规则串行执行套件。
- 保存源码版本、容器 image ID、测例镜像校验值、启动命令和完整串口日志。

## 准备状态

2026-11-11：镜像已在学校服务器拉取成功；已在不联网、不挂载主机目录、不使用特权模式的临时容器内完成启动与版本检查，容器检查后自动删除。

| 项目 | 实测值 |
| --- | --- |
| 基础系统 | Ubuntu 24.04 |
| RISC-V QEMU | 10.0.2 |
| LoongArch QEMU | 10.0.2 |
| 默认 Rust 工具链 | nightly-2025-01-18 |
| rustc | 1.86.0-nightly，6067b3631，2025-01-17 |
| cargo | 1.86.0-nightly，088d49608，2025-01-10 |
| riscv64-linux-gnu-gcc | 13.3.0 |
| riscv64-linux-musl-gcc | 11.2.1 |
| loongarch64-linux-gnu-gcc | 13.2.0 |
| loongarch64-linux-musl-gcc | 13.2.0 |
| Docker inspect 报告的镜像大小 | 26,822,477,681 bytes（逻辑大小） |

还包含 nightly-2024-02-03、2024-05-01、2024-08-01、2025-02-01、2025-05-20 以及 stable。上表的默认版本是镜像默认值，不等于项目选择的工具链。

项目选择 `nightly-2025-05-20`：rustc `1.89.0-nightly (60dabef95 2025-05-19)`，cargo `1.89.0-nightly (47c911e9e 2025-05-14)`。该工具链的 rustfmt、Clippy 及两个目标的预编译 core 均已在镜像中，构建保持离线。内核目标为 RV `riscv64imac-unknown-none-elf` 和 LA `loongarch64-unknown-none-softfloat`，Rust cfg 显示两者均未启用 F/D 浮点特性。

当前四十八项 QEMU 用例中四十六项通过，两项 LA NX（debug/release）为已知失败 XFAIL，不计通过；新增两架构 release/debug 的四项真实堆 OOM 路径。同时通过两个 ELF 的 ABI/LOAD 段检查、二十四项宿主算法测试、rustfmt 和双架构默认特性 Clippy。常规与压力配置覆盖 512 MiB / 1 GiB / 2 GiB；LA initrd 验证单独使用 4 GiB，原因见内存设计。NX 模拟器问题和有界 trace 方法见 design/paging.md。尚未运行比赛测试。

2026-11-14 用户态阶段：`run.pcMXh1Nk`（check/聚焦探针）与 `run.bjCd1kpv`（完整 smoke）归档摘要均为 `8f4f4afa31a6a8827f94676e0c379259a629206138ed1cd692927386df8403a5`，基于 `7b6965e` 的 dirty 工作区，镜像/工具链不变。原 46/2 口径保持；另列 RV user-probe debug/release 两项（每项三轮六场景及两项定向检查）和 nested-trap 一项。只有 RV 用户态自写探针，无官方测例或 LA 用户态证据；失败及审查过程见用户态阶段记录。

同日后续 ELF 阶段：`run.YAr1ptH0` 的 dirty归档 `230534ee86cafa99a742cc88a1868967e6664198b1f9b70f9a29ad6108d06043`，镜像/资源不变，宿主库测试增加为55项；默认双架构检查/构建、标准46/2和新探针保持。官方源write适配C的静态ELF以initrd投送，原checker2/2、退出0、回收平衡。适配C选项为-static -no-pie -Wl,--build-id=none，不等于原默认产物或比赛ext4参数；其他30个basic、LA用户态和平台得分未验证。完整复现见design/elf.md。
