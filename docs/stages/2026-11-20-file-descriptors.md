# 文件描述符阶段审查

由Codex在用户直接实现授权内完成，原暂停AgentHub不变；没有暂存、提交、push或平台上传。保留既有所有dirty分页/堆等成果。

问题：固定stdout常数和ENOSYS文件调用不能支撑Linux文件生命周期。实现共享打开描述、独立父子FD表/cwd、有界资源和RAII释放；文件操作在kernel-root的拥有型事件边界进行。当前后端真实读取ext4、写/create明确失败，未伪造stat或目录字段。设计理由/不变量/双架构/命令/完整SHA与提交草案见[文件设计](../design/files.md)。

| 快照 | 直接检查的证据 |
| --- | --- |
| run.b271479c / d6b21dd5… | 215宿主、双默认/contest Clippy、process/core、64槽/SP0、user/nested与默认双构建；强化孤儿标记后超时/恢复通过。此前孤儿探针前提缺失的错误结论已纠正 |
| run.38194758 / bce075e5… | 新cwd/真实磁盘FD probe：父子/dup共享偏移、独立open、局部close/cwd、路径/错误/FD100/128槽及整体资源恢复；task/fetch0 |
| run.2cd01048 / ab2e8e04… | 最终215宿主/Clippy+FD probe+默认同机32项，17通过/14失败/1fault，全执行；33资源记录独立复核平衡；task1是剩余失败、fetch0 |

所有归档均为7b6965e基础上的dirty源码，不代表已提交版本。最终FD和basic用相同RV二进制bdc413e6…；原text/cwd夹具补齐且来源/摘要明确，新旧盘不冒称相同输入。各快照检查范围分开，不把前一次完整回归当同SHA。

尚无可写文件、stat真实元数据、getdents、exec、pipe、mmap、LA用户执行、LTP或平台预编译盘验收。下一聚焦工作为VFS可写对象和真实元数据/目录接口，再接exec继承/替换；不得以把剩余调用改为成功常量缩短目标。文档/AI贡献由Codex撰写，开发者独立掌握程度未验证。
