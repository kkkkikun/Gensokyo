# 首轮官网导出日志审查

用户说明已完成一次官网提交，并将两份串口日志放在忽略目录 logs/officer。日志本身没有提交号、内核/测试盘摘要、QEMU宿主退出码或平台计分表，不能从它们反推这些值。用户当时提交的候选已在main发布，但这不是日志与Git对象的强校验对应。

原始RV日志SHA256 `49c71eb72c6acd3a735a5bcec2a11f935d034d5ffb1142b16338d64e0498d741`；LA `887f1243ae0a6a05d16adc294d726d64113737ec7c74bfb3c4c41dcb48720514`。原文和Zone.Identifier均未修改、未纳入Git。分析程序 analyze-submission-log.py 输出独立 submission-analysis.*，不会覆盖源文件；3项契约测试防止启动算测例、exit0算通过、截断算完整。

实测命令两架构均1GiB、smp1、网络/RTC；RV virtio-blk-device，LA virtio-blk-pci，无旧文档中错误混接的MMIO bus。宿主命令来自用户及导出日志首行，不把旧示例的smp2当本届事实。服务器另有smp2验证，仅作为参数兼容实验。

RV有basic-musl/glibc两个完整组，66次真实程序尝试，50 exit0、14失败退出、2用户fault，0拒绝/超时/不完整；66条frame/live/heap平衡，最后boot ok与shutdown，无内核PANIC/TRAP。使用固定参照ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538` 的原checker离线比较，两组各19满足断言、exit0、unknown0及资源平衡。**这是指定checker的输出比较，不是官网分数，也不证明官网盘与pre-20250615资产逐字节相同。**

LA日志只有内核内存/分页/堆检查、明确的 `LoongArch user/PCI path is not implemented` 和关机；用户测例尝试0。不能将LA启动通过记成basic通过。

主要失败簇：mkdirat(34)缺失，chdir目标创建失败；close/openat/unlink所需创建/写入路径不全；mmap/munmap用例文件长度0，mmap错误指针随后触发用户fault，先补文件写入再确认映射差异；execve(221)、pipe2(59)、mount/umount及times(153)未支持，getppid根进程语义缺口仍在。下一阶段按公共机制修复，不按测试名返回成功。

当前分析在 logs/submission-analysis.0021aa4e/summary.json。已独立断言RV66资源平衡/组和关机完整、LA0尝试；原始哈希及unknown provenance字段保留。实现/文档由Codex整理，无新的暂存、commit或push；先前候选发布授权不延伸到本阶段新变更。
