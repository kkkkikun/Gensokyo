# 独立进程族阶段验收

用户明确允许 Codex 自主实现，不依赖 MiniMax；原暂停/uncertain AgentHub 未恢复或改写。Codex 负责设计、实现、服务器验证、独立日志审查和文档；没有暂存、Git提交/push或平台提交。

目标是实际 fork/clone/wait 生命周期，不再以身份分配或弱输出断言代替。采用 eager 私有页复制、有界64槽、拥有型整数续点和非活动空间上的队列操作；选择理由、替代COW的取舍、安全/失败/孤儿/双架构边界与Conventional Commit草案见 [设计](../design/process.md)。

| 证据 | 实际范围与结果 |
| --- | --- |
| run.86e3ec63 / 5948a7da… | 首轮212宿主/Clippy、六进程原checker+core六项、内存/heap隔离、wait错误、Zombie上限/复用/孤儿、部分复制回滚、user/nested及默认双构建通过 |
| run.f8fe198d | 强化子fault探针错误地选了合法栈页，真实task1，不能记通过；原失败保留 |
| run.c85d58a8 / 2026a93f… | 修正探针后完整process-check通过；父退出/孤儿自旋族超时后下一ELF、69子/后代回收70身份、子fault waitstatus11、64整数槽/SP0恢复及原回归通过 |
| run.fa05b436 / 49e1a8a5… | 同机32项12通过/19失败/1fault，全部已运行；33资源记录平衡，任务因剩余失败退出1、取回0；实际RV二进制与强化检查相同 |
| run.020e5149 / f7b47025… | 18 Python契约及861文件隐藏过滤/空target离线双feature双ELF通过，task/fetch/overall0 |

完整SHA、镜像/工具链、命令、路径在设计及basic-baseline/delivery-build，全部为基线7b6965e上的dirty快照，不冒称已提交版本。Codex额外用独立PowerShell复核32项/unknown0通过项/33条frames和heap相等，摘要保留忽略目录commander-audit.json。

纠正过程：wait status EFAULT 最初误设保留Zombie，核对Linux v6.12后改先消费再写回；不掩去错误解释。子fault探针误地址是测试问题，不称内核故障已修。既有分页/堆/其他未提交成果完整保留，不把本阶段提交草案当既有大diff的提交授权。

下一聚焦阶段为 FD/只读路径及打开文件描述生命周期，再接exec/pipe/映射；fork时FD表副本需共享描述偏移、close/exit须释放引用，不能把每FD独立偏移当Linux继承。LTP按固定版本提前盘点/小批失败驱动，不等待全部basic；LA0/32为独立关键风险，需真实PLV3/trap/ELF/设备执行链。没有LTP/平台得分或全目标完成结论。
