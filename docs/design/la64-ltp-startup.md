# LA64 真实 LTP ELF 启动

后续 LA 启动总额调整见[启动页预算](la64-startup-pages.md)。下文旧快照预算按历史解释。


首批固定 `exit01`、`getpid01`、`getppid01`，从原发布盘的两个 LTP 目录取六个 ELF。LA 样本实际分用 musl 与 glibc，不能从只含 glibc 的 basic 样本推断两套 ABI 都可用。夹具使用原 libc、loader 字节和仓库现有只读路径绑定。原版 glibc loader 的默认目录包含 `/usr/lib64`，在夹具中将其显式绑定至实际库目录。musl 解释器用原 `/musl/lib/libc.so` 在 ELF 声明的 `/lib64/ld-musl-loongarch-lp64d.so.1` 暴露，不修改 ELF。夹具与原盘均通过独立摘要记录。

## 高地址固定 ELF

三个 LA musl ET_EXEC 的 `PT_LOAD` 从 `0x120000000` 起。LA 用户地址增加 4–5 GiB 的独立窗口，低窗和初始堆栈位置保持原值。窗口之间保留整段空隙，包含既有内核映射与设备范围。ELF 每个段、系统调用复制区间、VM 页区间与 heap 都必须完整落在一个窗口内。高地址主映像的 brk 仍从映像末尾开始并受原字节数上限限制，匿名 mmap 自动寻址仍从低窗选位。显式或命中 hint 的映射可使用可达高窗。RV 不增加第二窗口。现有 256 个启动页、mmap 单次上限、私有页所有权及回收机制保持适用。

虚拟范围准入不等于空闲。启动和 brk 的 fresh page 检查拒绝覆盖已有 PTE，mmap 的替换事务只操作 owned user page，copyin/out 继续从页表验证 user 位与读写权限。物理直映和内核页表复制机制不变。若更多 guest RAM 正好在高窗留下 kernel identity leaf，映射明确失败。定向测试以 1 GiB 复现成功路径，并以 4 GiB 的重叠布局验证该拒绝和回收。现阶段不承诺所有 guest RAM 配置的高地址用户程序可运行。

## clone 参数

Linux v6.12 的 `kernel/fork.c` 默认次序为 flags、stack、ptid、ctid、tls。LoongArch 走该顺序，RISC-V Kconfig 选择 CLONE_BACKWARDS，最后两项顺序反过来。公共服务在 syscall 边界按架构解码，后续仍使用原有分别复制父、子 TID、失败不发布子进程的事务。高地址探针故意在 TLS 参数槽置不同值，覆盖故障回滚、正确写入两个地址空间、fork 私有页、IPC 外的普通内存继承和回收。未扩展支持的 clone flags。
