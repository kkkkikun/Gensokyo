# 私有VM与启动输入阶段审查

用户直接实现授权内由Codex实现、架构审查、服务器验证和文档定稿，无暂存/Git/平台提交，既有dirty分页/堆等成果保留，原暂停AgentHub不变。

实现内容和取舍：页粒度拥有记录、真实匿名/文件private映射、PROT_NONE/EOF保留，候选完整页表事务确保错误回滚；不复制共享映射冒充MAP_SHARED，不用未映射地址假成功。普通解除/保护和heap/fork/物理帧生命周期一并处理，kernel叶不可替换，SIE0/kernel-root/TLB前置明确。真实故障/执行及注入区别见[VM](../design/vm.md)。

初次VM通过后原盘仍fault，反汇编/GLIBC源码定位AT_RANDOM遗漏，未把96/99未知当空指针根因。QEMU实际FDT32B熵、opaque seed、RFC标准派生与SP上方随机缓冲见[启动输入](../design/startup-random.md)，无弱fallback、种子日志或“生产安全已证明”声明。打包权限和默认feature Clippy失败保留，原run只读重包恢复、不重放分析/不改连接权限。

| 证据 | 范围 |
| --- | --- |
| run.80854287 / 56e0cff2… | 首轮VM内核/root/回滚/fork/heap/设备隔离与原user/nested/227/Clippy/双构建 |
| run.01fe3129 / 937c2a7f… | 真实用户VM private/fault/固定/洞/EOF/RX执行/8子与回收 |
| run.4bda80a9 / 0d78411a… | VM相关完整门及源夹具19/32，全失败保留 |
| run.e0b027f1 / e663a798… | 原盘过TLS分配但66 fault，不能直接判VM成功即原盘成功 |
| run.6b805071 / a469efd8… | 原解释器反汇编，原分析已完成、重新只读打包追回；未执行第二次 |
| run.67b6ba62 / 81fefece… | 新熵代码宿主通过、默认cfg unused失败，随后收窄feature |
| run.2d9acdb9 / 4a6a5c22… | 230/Clippy/全部相关VM/user/解释器/进程/恢复/metadata/FD/双构建，源夹具19/32 |
| run.4cc0636b / 29dc4445… | 同d83a77aa…kernel启动原盘：50exit0/14失败退出/2fault（含辅助），66资源平衡、原盘不变；匹配tag原checker每组19接受但96/99 unknown，支持状态仍未收口 |

原checker源码commit4b40ee92…与旧源8b58dd16…分列，来源、完整SHA/命令/位置及Conventional草案在两个设计文档，独立复核commander-audit.json。用户掌握程度未验证。下一阶段真实set_tid_address/set_robust_list与退出清理、再更新原盘支持数和候选交付门；初步可提交目标仍进行中，LA用户/可写VFS/exec/pipe/共享VM/LTP/平台得分等未完成项没有取消。
