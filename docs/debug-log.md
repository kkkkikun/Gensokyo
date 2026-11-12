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

## 2026-11-12：双架构致命同步异常

实现 RV stvec 与 LA EENTRY/ECFG 初始化、全部整数寄存器和架构 CSR 保存、原因解码及现场输出。汇编使用 Rust 提供的结构体偏移和帧大小；当前有效内核栈上保存后进入不可返回的 Rust 诊断路径。报告递归有原子标记保护，但无效栈和保存阶段的双异常仍不在支持范围。

首次运行快照 `runs/run.8daxSGDw`：RV 非法指令已进入真实处理器并输出完整现场，但宿主校验脚本误把 readelf 的 Num: 表头当符号行解析，导致校验失败。修复为只解析数字索引的符号行，内核异常入口无需修改。

完整验证快照 `runs/run.3TDNo06E`：原有十二项启动回归全部通过；新增两架构 × release/debug × 非法指令/断点共八项真实异常检查通过，总计二十项 QEMU 检查。ELF ABI/段检查通过，最终产物恢复正常 release 构建。

新检查按对应 ELF 符号验证精确故障 PC，核对 scause 或 ESTAT.Ecode、权限状态、全部 32 个 GPR、临时寄存器和 a0 哨兵，确认保存的 SP 等于触发前复制的原始 SP 且在启动栈范围内。非法指令/断点下不会将原始 trap value 误标为故障地址。宿主验证摘要保存在各日志旁的 `.check.json` 中，不进入 Git。

示例：LA release 非法指令输出 `ecode=13`、`esubcode=0`、`crmd=0x8`、`ecfg=0`，ERA 与本次 ELF 的故障指令符号一致。RV 非法指令 scause=2，断点为 3；LA 断点 Ecode=12。

格式与双架构默认特性 Clippy（`-D warnings`）快照 `runs/run.PzdBdcJ8` 通过。自检特性实际在 release/debug QEMU 中构建并运行，未宣称运行了这些特性的 Clippy。

本阶段未暂存、未提交、未推送。尚未实现异常返回、用户态陷入、定时器/外部中断和访存异常实测。

## 2026-11-12：启动内存与物理帧

在保留原异常阶段改动的工作区上实现，不创建新提交。入口通过 C ABI 保留原启动参数；RV 读取 OpenSBI DTB，LA 从 QEMU EFI 配置表分别查找 DTB 和 initrd。共同的无堆 DTB 解析器读取 RAM、保留区和载荷范围；主程序再保留内核/栈，分配位图元数据并移出可用区域。

初始实现快照 `run.mrGMWB6H` 在两架构正常启动与原二十项回归通过；观察到 LA RAM 的低/高分段，不能用单一连续区间覆盖空洞。代码审查还修正了 usable 依赖调用者先 normalize 的隐式前提，以未排序的公开输入加回归测试。发现未知/翻译/动态保留拓扑时停止而非忽略。

核对 QEMU boot.c 和 virt-fdt-build.c 后发现：LA initrd 由 EFI 配置表描述，设备树不能作为唯一来源；补充 EFI initrd GUID 解析，并测试真实 `-initrd` 载荷保留。该 QEMU direct loader 对高物理地址 initrd 的边界比较要求本测试使用 4 GiB；RV 采用 1 GiB。载荷仅为 64 KiB 合成字节，不宣称实现 initrd 文件系统。

安全审查明确区分可安全测试的整数区间/位图算法与物理访问：固件指针读取、位图 bootstrap 和实际页读写均以 unsafe 契约说明 RAM 真实性、当前映射和独占性；拒绝用于构造 slice 的空 EFI 指针。低层释放拒绝当前已空闲地址，但不声称能识别回收再分配后的过期别名。

最终 QEMU 快照 `run.nf02yX9T`：二十八项检查通过，包括原二十项、双架构在 512 MiB/1 GiB/2 GiB 下的六项全量耗尽/逆序回收、两项 initrd 保留。独立宿主页号集合核对 RAM 减保留区，覆盖物理空洞、DTB、内核、元数据和载荷。2 GiB 压力场景分别回收 RV 523728 帧、LA 523725 帧；数量随二进制布局改变，不硬编码为内核预期。

最终检查快照 `run.6rBQFmLG`：十二项宿主算法测试、格式与双架构默认特性 Clippy（`-D warnings`）通过。测试包括逐字节截断与畸形 DTB、区间规范化、保留来源、错误拓扑、容量/溢出、位图尾字、唯一分配、耗尽、非法/重复释放等。宿主测试只操作受控字节和数组，不执行物理访问。压力功能本身在 QEMU release 下运行，未声称其 debug 压力或特性 Clippy 已执行。

两个最终快照的上传源码归档 SHA256 相同：`45e61812abaf03dff27dae746f8d5549b7b27470e68d4da1abe7be32ce4d47bc`。基线为 `cb707fef919a79d7366e25866cfba7785ab29b64`，工作区 dirty=true。新远程脚本保留远端 source.tar.gz、校验上传摘要，并通过带 pipefail 的 tee 保存完整 task.log；本地 run.txt 和测试摘要随产物取回。上述源码快照早于本条验证记录的补写，内核代码相同。

本阶段无堆、无分页、无 SMP；页不保证为零，尚无连续多页分配、RAII、引用计数和用户态支持。尚未运行比赛测例，未暂存或提交。
