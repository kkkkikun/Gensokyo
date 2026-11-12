# Gensokyo

用于操作系统比赛与学习的 Rust 内核。当前可以在 RISC-V / LoongArch QEMU virt 上启动、检查 BSS/data、诊断致命同步异常并关机。

当前支持单核内核态、启动内存发现、物理页分配/回收和致命异常诊断，尚无异常返回、中断处理、分页、堆、进程、文件系统或用户态，尚不能运行比赛测例。核心代码没有第三方 crate 依赖。

## 在服务器构建

在本地 WSL/Linux 项目目录执行。服务器需要已验证的 SSH 登录、Docker 与 rsync，本地需要 SSH、tar、rsync。

```sh
# 首次配置；如果 config/remote.env 已存在，请直接编辑它。
cp config/remote.env.example config/remote.env
# 填入目标 SSH 别名或 user@host、端口等个人参数。

bash scripts/remote.sh build   # make all，生成两种架构 ELF
bash scripts/remote.sh smoke   # 启动回归 + 双架构真实异常和现场验证
bash scripts/remote.sh check   # rustfmt + 宿主算法测试 + 双架构 Clippy
```

`config/remote.env`、日志和二进制不进入版本控制。远端脚本使用固定摘要的比赛镜像，不自动安装软件或拉取其他镜像。

每次运行上传独立源码快照，放在服务器 `~/Competition/Gensokyo/runs/` 下；共享编译缓存放在 `cache/target/`。每次任务限用 8 CPU、16 GiB 内存，不联网、不使用特权容器。结果取回到本地 `logs/remote/run.XXXXXXXX/`，包含生成的 ELF、`run.txt`、完整构建/检查 `task.log` 和测试日志。`run.txt` 记录基线 commit、工作区是否有未提交修改和实际上传源码归档的 SHA256；归档保留在远端快照中，上传后校验摘要。失败的任务也会尝试取回日志。

快照和缓存会保留，便于复现；当前未实现自动清理。容器以 root 运行，会在快照和缓存中生成 root 拥有的文件，但不会挂载本地原始源码或服务器其他工作目录。

## 在已有工具链的环境中构建

在比赛镜像内，或已安装指定 Rust 裸机目标与 QEMU 的 Linux 环境中：

```sh
make all                         # kernel-rv、kernel-la，ELF 格式
make run ARCH=riscv64             # 编译并单核启动
make run ARCH=loongarch64
make smoke                       # 启动/异常/内存回归 + ELF 检查，恢复正常 release ELF
make run ARCH=loongarch64 FEATURES=trap-illegal  # 查看真实非法指令异常现场
make run ARCH=riscv64 GDB=1       # 暂停启动，等待容器内 1234 端口的 GDB
```

`make all` 使用离线且锁定依赖的构建。Cargo 配置放在非隐藏目录 `config/`，不依赖 `.cargo/`。当前启动命令只用于内核初始化验证，尚未接入比赛磁盘和网络设备配置。GDB 的跨服务器端口转发尚未封装。

内核使用镜像已有的 `nightly-2025-05-20`，目标为 `riscv64imac-unknown-none-elf` 和 `loongarch64-unknown-none-softfloat`，当前保持 FPU 关闭。内核不生成浮点代码；用户程序以后使用硬浮点 ABI 时，需另行实现浮点权限和上下文管理。不同内存大小可通过 `MEMORY=512M make run ARCH=loongarch64` 等方式验证。

## 从哪里开始读

1. `kernel/src/arch/riscv64/entry.S`：固件跳转后如何设置栈并进入 Rust。
2. `kernel/linker.ld.in`：代码、只读数据、data、BSS 和启动栈的布局。
3. `kernel/src/main.rs`：清 BSS、检查数据、打印、关机与 panic。
4. `kernel/src/console.rs` 与 `kernel/src/arch/`：格式化输出和平台操作。

异常路径可从 `kernel/src/arch/{riscv64,loongarch64}/trap.S` 的寄存器保存入口读起，对应的 `trap.rs` 定义各自现场与 CSR 解码。公共 `kernel/src/trap.rs` 负责输出和递归报告保护。现在没有异常返回路径，不可用于用户态陷入或调度。

## 文档

- [文档资产维护指南与阶段索引](docs/documentation.md)
- [开发路线](docs/roadmap.md)
- [评测环境与镜像摘要](docs/evaluation-environment.md)
- [启动设计与边界](docs/design.md)
- [内存发现与物理页分配](docs/design/memory.md)
- [验证记录](docs/debug-log.md)
- [AI 使用记录](docs/ai-usage.md)
- [参考来源](docs/references.md)

算法库宿主测试通过 `cargo +nightly-2025-05-20 test --lib --offline --locked` 运行，不访问真实物理地址。正常启动执行基本内存检查，`FEATURES=memory-stress` 耗尽并回收所有可用帧。

下一阶段实现页表和内核虚拟地址布局。用户态进入、异常返回、中断和完整上下文切换将分阶段验证。正式比赛提交前还需确定代码许可证并完善提交材料。
