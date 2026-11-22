# 真实ELF解释器阶段审查

在用户直接实现授权内由Codex完成实现、源审、服务器验证和文档；既有dirty改动保留，未暂存/commit/push/平台上传，原暂停AgentHub不变。

目的：修复原盘ET_DYN/PT_INTERP与静态适配之间的真实差异。显式解析角色和加载bias，先验证/规划再分配两幅映像，真正进入声明解释器，提供主映像PHDR/ENTRY和解释器BASE的auxv。零页隔离、kernel U0/W^X和拥有型Space回滚保持；通用只读boot绑定提供原盘中真实的解释器目录，不按测例名处理或改盘。

自写独立PIC链先核对ABI再跳转main，连同缺文件回滚、writev/前缀错误、单线程exit_group实跑；最终run.d4ee1b83/256ae9a5…有227宿主、双默认/contest Clippy、进程/预算/64槽SP0、core6、metadata/FD与源夹具19/32（12失败/1fault）回归，33资源记录平衡。task1如实保留功能失败，fetch0，不是全部通过。

原盘先run.5fbf005d真正进入解释器但不可见错误，补writev后run.4ca121cc显示FATAL:kernel too old；读实际GLIBC2.35及源后，将RV/Linux声明目标与真实项目版本分离，不冒充宿主/完整4.15支持。最终run.4d6ceec2/21212486…用同一735aad50…RV二进制，66次到达TLS分配失败，unknown48/222，原盘不变、66资源记录平衡，上游判分未应用。最新缺口是匿名mmap/VMA，不跳过解释器或返回虚假映射指针。

完整SHA、命令、源码/数据出处、取舍、不变量、双架构差异、保留的脚本/版本失败与Conventional提交草案见[设计](../design/elf-runtime.md)。LA仅构建/旧能力，FPU/TLS/完整动态链接、可写VFS、exec/pipe/LTP/平台仍未完成，初步可提交目标保持进行中；开发者独立掌握程度未验证。
