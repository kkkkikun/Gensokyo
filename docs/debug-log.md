# 验证与调试记录

## 2026-11-11：最小双架构启动

环境：学校服务器、固定摘要的 os-contest:20260510、QEMU 10.0.2、nightly-2025-01-18。容器关闭网络，使用 8 CPU / 16 GiB 上限。

源码快照：`runs/run.acY2G96L`；本地结果：`logs/remote/run.acY2G96L/`（不入 Git）。

| 检查 | 结果 |
| --- | --- |
| RISC-V 正常启动、BSS/data、打印、关机 | 通过 |
| RISC-V 主动 panic、错误输出与退出 | 通过 |
| LoongArch 正常启动、BSS/data、打印、关机 | 通过 |
| LoongArch 主动 panic、错误输出与退出 | 通过 |

四项 QEMU 均在 15 秒超时前退出，实际状态均为 0。panic 是否发生由输出验证，而非把状态 0 当作正常启动成功。测试结束重新生成不含 boot-panic 特性的两个 ELF。

构建使用 `--offline --locked`；镜像中旧 `/root/.cargo/config` 引起弃用提示，但不影响构建。未修改镜像的全局 Cargo 配置。

上传时观察到本地与服务器时钟相差约 48 秒，tar 报告新文件时间戳在未来。后续解包使用服务器当前时间，不修改服务器时钟，也不统一设置成过旧时间，以免共享 Cargo 缓存忽略源文件变化。

后续检查快照：`runs/run.8v1KqvAc`。rustfmt 检查与两个裸机目标的 Clippy（`-D warnings`）均通过；上传解包使用服务器时间，时间戳警告已消失。此检查只针对当前默认特性，主动 panic 特性由前述启动检查覆盖。

`readelf -h` 确认两个最终产物均为 ELF64 EXEC，机器类型分别为 RISC-V 和 LoongArch，入口均为 `0x80200000`。已检查远端源码快照没有 `config/remote.env`，本地 Git 也会忽略个人连接参数和生成产物。Git 仓库已初始化，尚未创建提交。

本地从 PowerShell 启动 WSL 时偶发 `Wsl/Service/0x8007274c`，重试后恢复；这是本地连接入口的故障，不能记录成已执行远端检查成功。未为此修改 WSL、SSH 或服务器的系统配置。

未验证：异常处理、MMU、SMP、堆、设备驱动、文件系统、进程或任何比赛测试通过率。

## 2026-11-12：布局输出与真实 BSS 清零验证

开发者自行声明链接符号、加入地址/栈大小/重叠情况打印，并运行格式化。AI 检查后确认启动输出正确；格式和双架构 Clippy 检查随后通过。

检查 release ELF 时发现 `.data` 和 `.bss` 原来均为空，两个 AtomicUsize 探针被优化掉。因此前一阶段日志中的 `BSS/data checks passed` 不足以证明进行了真实内存检查；原先的测试结论需要这一限制。

修复内容：探针改为启动阶段独占的可写 usize，使用 volatile 访问；清零前写入并读回 `0xa55a`，清零后检查为零；同时检查 DATA 初值。先确认探针范围和 BSS/启动栈不重叠，再执行清零。增加 64 KiB 栈大小等布局断言。

测试源码快照 `runs/run.NEQKkYo3`：两架构正常启动、主动 panic、故意跳过清 BSS 的反向测试，共六项通过。反向测试确实读取到残留的 42330（`0xa55a`），随后报告 `BSS clearing failed`，没有输出启动成功。最终 ELF 已恢复为正常构建。

`readelf -SW` 确认修复后的 RISC-V ELF 中 `.data`、`.bss` 各为 8 字节。两架构启动输出均显示非空 BSS、64 KiB 栈且无重叠；具体地址随二进制变化，不作为固定测例数据硬编码。

检查快照 `runs/run.8Qh3bEvT`：rustfmt 与双架构默认特性的 Clippy（`-D warnings`）通过。自检特性由上述实际 QEMU 测试覆盖。

本阶段未创建新提交、未推送；当前仍只有用户授权的空初始化提交。

## 2026-11-12：提交前双架构兼容性审查

用户审阅当前基线后授权提交，并提出 LoongArch 兼容性顾虑。审查发现初始 RV gc 和 LA LP64D 目标允许生成浮点代码，而当前未管理浮点上下文。改用 RV imac 和 LA none-softfloat 目标，入口明确关闭浮点权限。工具链选择镜像已安装完整组件和两个目标的 nightly-2025-05-20，未安装新组件、未联网构建。

链接地址按架构分支分别定义，当前物理入口均保留 `0x80200000`。核对 QEMU LA 高低内存映射，明确当前布局不是两架构共同的虚拟内存模型；后续内存发现、页表/TLB、异常、中断、PCI 及用户态浮点现场仍需独立实现和验证，详见 design.md。

检查快照 `runs/run.7o11mTWi`：新工具链的格式检查和双架构 Clippy（`-D warnings`）通过。Rust cfg 确认两目标均没有 F/D 特性。

最终启动快照 `runs/run.O8N3teLs`：共十二项 QEMU 检查通过——每架构 release 正常启动、主动 panic、缺少 BSS 清零检测、debug 正常启动，以及 512 MiB / 2 GiB 正常启动（原正常启动为 1 GiB）。最终恢复默认 release ELF，两个 ELF 的整数 ABI、机器类型、物理入口、LOAD 段分离检查也通过。

`scripts/check-elf.py` 校验 RV e_flags 的浮点 ABI 位为 soft，以及 LA ABI modifier 为 LP64S，避免仅凭程序启动就认为编译目标正确。尚未运行比赛测例，也未声称实现用户态硬浮点兼容。
