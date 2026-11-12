# 评测环境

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

现已完成二十八项 QEMU 检查（原二十项加六项物理页耗尽/回收、两项 initrd 保留）和两个 ELF 的 ABI/LOAD 段检查，并通过十二项宿主算法测试、rustfmt 和双架构默认特性 Clippy。常规与压力配置覆盖 512 MiB / 1 GiB / 2 GiB；LA initrd 验证单独使用 4 GiB，原因见内存设计。尚未运行比赛测试。
