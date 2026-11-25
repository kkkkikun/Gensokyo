# LA64 原始发布盘 basic 启动

后续的解释器实现与证据见[有界分段读取设计](elf-interpreter-reads.md)。以下保留原阶段历史布局和验证边界。


`pre-20250615` 的 LoongArch 镜像根含 `/musl` 和 `/glibc`。两组抽查的六个 basic ELF 每对 hash 相同，均为 LP64D 动态 ELF，需要 `/lib64/ld-linux-loongarch-lp64d.so.1`。目录名表示盘内测试分组。是否使用某一 libc 由 ELF 解释器及其运行库决定。

原盘的 loader 存于 `/glibc/lib`，根目录缺少 `/lib64`。公共启动配置已经通过 `/lib` 给 RV 暴露打包库。LA 配置另外声明 `bind-optional /lib64 /glibc/lib`，并保留相同的两组目录和每程序 5 秒预算。构建按目标架构选择配置，`ReadOnlyNamespace` 解析原文件的 inode，在同一持有的 ext4 volume 上读，源不存在时跳过可选绑定，真实格式、类型和 I/O 错误仍传播。解释器查找继续使用普通 ELF `PT_INTERP` 绝对路径，后续 `execve` 复用同一命名空间。

这比改 ELF 或在 loader 实现中尝试猜测路径更明确。源文件和策略分别存在，既有装载权限、大小、边界与释放检查保持适用。实现只调整 LA 启动配置，无新增 unsafe、页表、trap 或堆分配路径。这个绑定匹配该发布盘布局。RV 使用原配置，旧静态盘的兼容性由缺省绑定与相关回归验证。

原盘从固定压缩摘要解压并以 QEMU readonly=on 打开，完整 raw SHA 在执行前后核对。服务器 transport 每次独立源码快照，重复试验可复用已校验的同发布压缩件，仍独立解压、构建和执行。原串口观察与固定发行 checker 的逐项状态在阶段记录中给出。[LA64 原盘阶段证据](../stages/2026-11-24-la64-release-basic.md)
