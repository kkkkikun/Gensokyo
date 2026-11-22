# 元数据/目录阶段与真实原盘检查

用户直接实现授权下，Codex实现、源审和服务器验收；无暂存、Git或平台提交，原暂停AgentHub未恢复。

1. 真实ext4 Metadata：Linux creator/extra_isize、UID/GID高位、实际512B扇区、signed/extra时间，纠正普通目录高size语义；RV64 stat/dirent字节布局与padding集中实现。
2. 真实fstat/newfstatat/getdents：kernel-root文件事件，目录共享cookie、独立open/rewind、按记录的用户故障前缀语义。无新unsafe/汇编，全生命周期保持FD/Space所有权。
3. run.c8e59f0a/0d7569e9…的220宿主/Clippy通过，probe因debugfs拒绝@-1而失败；原错误保留，修正可接受位型并启动前核对盘字段，未放宽预期。
4. run.6385fe8a/cb418c5d…的真实metadata/FD探针与默认双构建通过，源夹具19通过/12失败/1fault，全32执行，33资源记录平衡。同RV二进制与前一check轮一致；独立PowerShell解析完整128字节和审查源码/summary。
5. 随后用官方预编译原盘作提交前检查：run.adadeec1/7c3cdfdd…、资产发布SHA2b59aee4…/raw95973543…核对，66 ELF全NotExecutable、U执行0。抽样ET_DYN/PT_INTERP与此前静态适配不同，不能将源夹具数迁移为原盘通过。

完整SHA/命令/来源/设计理由/双架构限制与Conventional Commit草案见[metadata设计](../design/file-metadata.md)；原盘输入、协议与下一优先级见[原盘审查](../platform-image-audit.md)。当前仍未达到真实原盘提交验收，先推进PIE/解释器/auxv，再按实际失败补机制。无可写VFS/exec/pipe/mmap、LA用户态/LTP或平台得分结论。AI贡献由Codex定稿，开发者独立掌握程度未验证。
