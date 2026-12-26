# 官方预编译原盘首次验收（2026-11-20–22 历史归档）

> [!NOTE]
> **历史里程碑归档**：本文档忠实保留 2026-11-20 至 2026-11-22 首次接入官方 `pre-20250615` 预编译原盘时的阻塞取证与早期推进记录。截至 Phase 39（官网 Run 22 `74aaec8`，2026-12-26），双架构官方只读原盘已实现 **RV64 24/24 与 LA64 24/24 全组通过**（功能分 `2094/2094` 全满分，官网总分 **`2815.1168`**），最新状态请见 [操作系统设计与分析文档](final-design-report.md) 与 [官网成绩对照](performance-scores.md)。

2026-11-22最新：线程登记/退出清理已完成。固定pre-20250615原盘（run.33d22ddc）66程序均实际运行，两组各19通过/12失败/1fault；匹配tag原checker接受的19项现unknown0、exit0且资源平衡，不是平台得分。234宿主/双Clippy/用户与线程/进程/恢复/VM回归、源夹具19/32保持；过滤隐藏文件/空缓存离线双ELF构建run.765dfce0通过。LA官方0、LTP未执行；默认协议run.9ed8e4b2也通过（两组/空盘/无盘/双启动）；公开候选文件清单已审阅，尚未暂存或获准提交。见[线程阶段](stages/2026-11-22-thread-exit.md)。

以下较早记录按其阶段快照保留，不代表当前状态。

最新：已补[VM](design/vm.md)和真实[AT_RANDOM](design/startup-random.md)，未修改原盘的run.4cc0636b/29dc4445…实际观察50 exit0、14失败退出、2fault（含两辅助）、66资源平衡。来源完全匹配tag commit4b40ee92…的原checker重新应用到原串口，每组32项有19接受；因启动96/99仍未实现，工程分类为19 unsupported/12 failed/1fault。**不等于完整19项支持、全部通过或平台得分**，下一步线程登记/清理，目标仍进行中。以下是各历史阶段的真实失败和设计依据。

匹配判定器源码是公开repo的pre-20250615 tag，独立浅/稀疏检出后逐次核对HEAD=`4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，没有切换/覆盖原8b58dd16…检出或测试文件。运行`scripts/adjudicate-platform-basic.py`仅读取既有观察和每项切片，不构建/重跑QEMU，不覆盖原summary；每项保存原checker结果、完整日志/marker/内核退出/unknown/资源，exit0和原checker接受与完整支持分开。

最终判断在忽略`logs/remote/run.4cc0636b/logs/platform-probe.5eyX04fc/adjudication-302f77a9/summary.json`，摘要SHA `bbaa94889d608f869f1d9f076c42596c65734f1386e41287e49cc3255e1bba63`；前一只读判定的原观察字段upstream_verdict仍为not_run，已在新判定中明确更新accepted/rejected，保留旧目录而非改记录。匹配原checker未改；适配器别名/END按该源语义使用，哈希/源码版本在判定摘要。不是平台评测结果。

11/20后续：通用PIE/真实解释器/auxv和只读绑定已接，原盘66个程序不再装载拒绝，均进入实际GNU解释器。取回writev错误后发现uname版本混用、继而发现真实匿名mmap/TLS分配阻塞，当前仍66 Exited127、主程序未完成；没有原盘通过数。阶段/原始失败与ABI目标声明见[动态运行](design/elf-runtime.md)，下文保留首次NotExecutable证据。

2026-11-20。为核实“初步可提交”而实际使用原始官方资产，不能只依据static构建适配的19/32源夹具。**本次66个ELF装载尝试均拒绝，实际U态执行0项，上游checker未运行，没有通过数或平台得分。** 这不是最终可提交版本。

## 来源与传输

直接读取[官方pre-20250615发布](https://github.com/oscomp/testsuits-for-oskernel/releases/tag/pre-20250615)与GitHub API资产元数据。RV资产id264113517，`sdcard-rv.img.xz`为284247048字节，官方发布SHA256 `2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087`；本地下载与服务器上传后均严格相等。tag指向commit `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，与此前源夹具ref8b58dd16…不同，不擅称已有checker匹配该资产构建。原JSON/下载压缩文件保留忽略目录，不入Git。

native运输新增固定platform-probe任务：只接受上述路径/大小/摘要的公开测试资产，独立于源码/凭据上传到新run，服务端再校验后才启动driver。不改现有镜像或权限，仍8CPU/16GiB/smp1、非特权、无网络容器；未挂载原宿主根或安装/拉镜像。源码归档排除整个平台资产目录，防止部分下载/大镜像混进源码；恢复仍仅取原run，不重放。

脚本先列xz大小并限制8GiB以内，解出4GiB原盘到本次独立server runtime目录，chmod只读且QEMU readonly=on；不mount/repair/改ELF/修盘。compressed和raw均留存服务器，raw不重复塞入结果包；完整日志、超级块/目录、抽取原ELF/readelf/SHA和summary取回。Linux构建本身不依赖Windows；native只是WSL命令不可启动期间的开发运输。

## 实际运行与观察

run.adadeec1，dirty源码归档 `7c3cdfddf1968fb42529d584f675b9b1321754cdcea62f3adb2336d1a3ca5c88`，固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`、nightly-2025-05-20、QEMU10.0.2。`bash scripts/platform-probe.sh`执行make all后无initrd启动默认两组计划，带网络/RTC设备、smp1；主机上限400秒，实际没有用户超时。task/fetch/overall0只表示观察器完整收集，**不表示任何用例通过**。

RV kernel SHA `d5f8721de1ff5b2f5cd255ee96b0247edb08010258ce61801fec60ac61fcc185`与源夹具19/32相同，LA `611d76d64f2bdb9df08edb2609b84e012f6087cb8fb02d1acf5242e1903113e9`。原盘SHA `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`在启动前后相等。块4096B、1048576块/4GiB，clean，inode256，含extent/64bit/flex_bg/huge_file/metadata_csum等。只读FS发现musl/basic和glibc/basic各33个ELF（含辅助），无discovery限额/缺目录伪通过，66次都明确报告NotExecutable并正常回收、关机。

直接查看所抽取write/getpid/uname/brk/gettimeofday/sleep各两目录共12 ELF：ELF64/LE/RV、Type DYN、RVC/double-float标志，主LOAD从虚拟0开始；write入口0x1000，PT_INTERP指向`/lib/ld-linux-riscv64-lp64d.so.1`。当前验证器只接受ET_EXEC，因此未进入更后面的映射/解释器阶段。根实际仅musl/glibc和lost+found等，无/lib；后续还须核对实际解释器位置、链接与文件命名空间，不能假设路径可用。

两份write的动态表额外直接解析出无DT_NEEDED、DT_RELASZ0；这是样本事实，不能推出任意PT_INTERP可忽略或其语义无用。当前还没有PIE加载偏移、解释器映射、完整auxv或用户浮点状态；不把ELF头改EXEC、删interp、映射空页或改编译选项当作原盘兼容修复。

`report-platform-probe.py`按每个真实内核执行边界记录rejected/faulted/timed_out/failed_exit/exited_zero_unjudged、unknown调用和资源，保存完整负面结果。upstream_verdict始终not_run，待固定匹配checker版本再独立判分；它不是basic判分器。源码检查器与原盘版本未混用。证据在忽略的`logs/remote/run.adadeec1/logs/platform-probe.PcQO0dt6/`，原压缩和raw在server run保留。

## 下一阶段入口

先形成通用ELF计划/加载事务：区分EXEC/DYN/解释器，保持用户零页隔离与地址边界，按真实load bias校验所有段/entry/phdr；实际解析/装载被请求解释器，构造正确argc/argv/env/auxv，入口与AT_ENTRY/AT_BASE/AT_PHDR一致，失败完整回滚。文件命名空间/解释器实际位置先取证再定策略，放在明确boot/VFS策略中，内核不识别测例名或预期输出。

随后按真实解释器指令/系统调用失败补用户FP上下文、映射/保护、TLS/基础进程ABI等，不根据double-float标志就宣称FP已可用。保持旧静态夹具、错误/回收和双架构构建，首先在原盘实际进入U并完成少量原程序；再应用匹配版本checker。无原盘通过前不进行“可提交”完成标记或擅自上传。

Codex直接查阅、下载校验、实现观察运输/脚本、运行服务器和亲自审查原件；没有依赖MiniMax或恢复其暂停目标。没有暂存/commit/push/平台提交；开发者独立掌握程度未验证。
