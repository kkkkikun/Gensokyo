# `/proc/<pid>/stat` 的调度状态

原 LA `wait401` 的子进程通过 `/proc/<ppid>/stat` 轮询第三字段，等父进程真正进入等待状态再退出。对照 Linux v6.12 `fs/proc/array.c` 的字段顺序和 LTP `tst_process_state.c` 的实际扫描方式，提供字段 1–6 的有界前缀 `pid (comm) state ppid pgrp session`。其余 Linux 字段暂未导出。

状态来自 Family 的实际调度槽。Ready（包括当前 syscall 所属的任务）为 R，等待子进程、阻塞文件、等待随机源、等待 [clock_nanosleep](clock-sleep.md) 截止为 S，已终止但尚未由等待回收的任务为 Z。任务回收或离开本家族后从数字目录消失。只在相应调度状态真实成立时才输出该字母。当前不导出内核 supervisor 的数字目录，也未添加 job stop/D 状态。既有在 trap 内忙等且不调度的 101 号睡眠不会被改写成可采样的阻塞状态。

`ReadOnlyProc` 在构造时为最多 64 个任务预留可失败的缓冲，之后在内核根、调用 VFS 前用当前 Family 槽和 TaskTable 身份刷新值快照。VFS 不持有任务、用户页或调度器的借用，刷新不分配。`comm` 来自实际程序 basename，最多15字节。fork 继承，只有成功提交 exec 时才更新。父、组、会话均从实际 TaskTable 读取。数字路径按有界十进制解析。`/proc` 枚举现有任务，PID 目录内可枚举 stat，目录相对路径和只读规则与现有 proc overlay 共用。

Proc 节点是值类型，以 PID 加家族内唯一的 incarnation 绑定对象，fork 以成功发布序号分配。文件描述可跨调度保留，但下一次 read/metadata 重新核对 incarnation，回收后返回 NotFound。即使同数字 PID 后续复用，旧句柄也不会跟随。每次读取使用该次调用的快照和偏移，连续分片跨调度可能看到不同状态。未添加全局可变索引、unsafe 或页表变动。实现由 RV/LA 共用。

定向测试验证实际 R、父 wait S、子 pipe S、zombie Z、回收后旧 fd 失效。宿主测试用同 PID 的两次 incarnation 验证旧句柄不会读到新任务。`wait403` 的 tainted 文件不在本阶段。
