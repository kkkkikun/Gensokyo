# 线程登记阶段审查

用户授权 Codex 自主实现，不依赖 MiniMax。原暂停 AgentHub 状态不变；未暂存、commit/push 或提交平台，既有未提交分页/堆成果保留。

本阶段完成真实任务 TID/robust head 登记与查询、普通 fork 空登记、退出前有界 owner-death 清理。所有权、用户隔离、trap/恢复时序、Linux 独占 mm clear-tid 规则、替代方案和边界见 [设计](../design/thread-exit.md)。选择适合当前私有单线程模型，不宣称全局最优或已支持共享线程/PI/futex。

服务器固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`、nightly-2025-05-20/QEMU10.0.2、8CPU/16GiB、smp1、非特权无网络容器。以下均为 dirty 源归档，基线 HEAD 7b6965e 不是被测提交。

| 快照/源归档 SHA256 | 实际结果 |
| --- | --- |
| run.083516ea / e4d7a04ff5253d3385faca6650a23deb9985bfdd7430b6e4b5809e5d3be9bb9a | thread-core：234宿主、默认双Clippy、contest RV Clippy、真实owner-death/只读拒写/回收、原36用户场景+2定向与nested、默认双ELF通过；task/fetch0 |
| run.f133a717 / 6209fdfaab99d81fac73db65d7ffe472a8ded6f7cff252769f21834a5798a5b7 | 初版用户探针在other-task query失败，退出99，1子/2回收、unknown0、资源平衡；不得丢弃该失败 |
| run.3de1dbff / 3f4da5eaee40931760475c46cd711419a118aa3d905cfe8bc15030015f713af8 | thread-check：登记/查询/父子握手、3子4回收、unknown0、帧/heap平衡；process/resume/VM探针均通过；源夹具basic19通过/12失败/1fault，故task1、fetch0 |

完整日志在忽略目录 logs/remote/各run下，不能入Git。core与check的RV kernel SHA256均需与后续原盘核对；core产物为 `5b140056cab5ed2171aff04fc29ee9ae48e93315701bc247ed609f7202b712e5`。

探针首轮根因是测试时序假设：延后事件会使调度器选择另一个任务，child 尚未登记时查询可以正确得到空 head。修正为父进程观察 child 登记后发布自己的 ack head，child 观察 ack 后验证状态并退出。未改内核以迎合原测试。普通 fork 独占内存意味着父进程无法观察已销毁子空间的退出写入，因此真实页写入另由内核 inactive Space 探针验证，不编造用户级共享观察。

新原盘run.33d22ddc，dirty归档b951187232d4a4ae432ed1d93d329a28c1b61ee42161b7c33c5b82c840aaf295，RV产物与core/check相同。原盘摘要保持95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8，66条资源平衡，无拒绝或超时；50 exit0/14失败exit/2fault仅是观察。匹配release tag4b40ee92的未改checker新判定目录adjudication-bce0a4ba，两组各19 passed/12 failed/1 fault；19 passed均unknown0。旧96/99未知结论保留为此前快照。过滤隐藏文件、空target的独立离线双ELF构建run.765dfce0也已通过。LA仅构建，官方用户态0；LTP未执行，平台未提交、无得分结论。

提交草案（仅文字，验收后补原盘证据）：

```text
feat(task): track thread registrations and clean private task exits

Keep TID and robust-list registrations per task, reset them on fork, and
copy get_robust_list outputs in Linux order. Walk owned user words with
bounded checked accesses before releasing a task address space.
Follow exclusive-mm clear_child_tid rules; shared futex and PI queues
remain unsupported. Validate host, physical memory and user lifecycles,
process/resume/VM regressions; retain known basic failures.
Codex implemented, reviewed, tested and documented this stage.
```


补充独立交付审查：run.765dfce0归档4c472db9b91c1bec7c237baa484579c321d2fe025ae76fea8b0ca1510453600a，18项Python契约在Linux服务器全通过、903个过滤输入、空target的可选suite/默认双ELF通过。独立逐文件核对kernel/vendor/config内容与当前实现相同；无隐藏输入、私有配置、logs/tests-artifacts或ELF二进制输入。过滤树构建路径不同导致带debug信息产物摘要不同，不能声称与原盘运行是同一二进制；本次证明相同内核源码独立重建。

run.9ed8e4b2归档f0d48ce0cf906b9add31597395f1e17a65b9798cea32b403cec6f5828e5565b4，contest-boot实跑默认make all、两组顺序与原checker、跳过非配置程序、只读与可写提供盘/网络RTC设备、空盘和RV/LA无盘启动关机，task/fetch0。此处的静态源夹具与上述原盘预编译程序分开，不互相替代。LA仍没有官方用户程序支持。

原盘观察摘要93bb4af1cc5cbf29f8be4a887aa0a17412a183a4f25222f6f46541d407c320f2；新判定摘要5f4272b831b2f3460e45be23571b739680d0b884ced1f70b6e9832de9ff69614。主指挥再次核对66条平衡、两组各19真passed、core/check/原盘RV二进制相同，记录commander-audit.json于忽略run目录。源码/构建入口已具备一次有限功能候选的实际证据；尚无平台反馈或有效成绩，不把省赛资格/完整交付材料认定为已达成。

上述提交草案验证正文应补充：234 host tests; thread/process/resume/VM probes; original release musl/glibc basic each 19/32 passed, 12 failed, one fault; filtered offline dual build and default dual boot. No LTP, LA official user tests or platform submission. 原始失败、known LA NX XFAIL保持。全部修改仍未暂存。
