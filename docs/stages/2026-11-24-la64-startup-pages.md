# 2026-11-24 LA64 musl 启动页预算

上一批 `run.OVUSX7hf` 中，LA musl 原始三项越过高地址窗后被 256 页初始总预算拒绝。glibc 三项主体 TPASS/exit0。相关旧基线、固定工具链与资产来源见[上一阶段](2026-11-24-la64-ltp-core.md)。

## 实测布局与实现选择

从已校验的原始 LA 盘只读取出 musl 解释器 `/musl/lib/libc.so`，SHA256 `816cff1d1abbef3f1423bbce01a56f00c97b6ff8e20d49966c9d4b6d27e5e7be`，与既有夹具库清单匹配。原 ELF、解释器的程序头和取整计算见 `logs/la-ltp-core-inventory/startup-page-layout.txt`。主映像 exit01 为 51+30 页，其余 50+30。解释器为 175+4 页，栈 16 页。独立算得实际总量 276、275、275 页。原拒绝日志的 260/259/259 是主映像加解释器，比较时另有栈。

LA 设置 288 页启动总额，RV 维持 256 页。首阶段主映像与最终解释器预检使用同一合计逻辑，按原区间权限、重叠策略和页分配规则运行。失败通过原所有权回卷。相对旧额单份启动私有页增量最多 32 页，一对父子最多增加 256 KiB 启动数据页。页表、普通运行时扩张和任务元数据单独计算。2 MiB 内核堆、主 ELF 1 MiB、brk 和 mmap 政策未扩大。增加实际成功 fork 帧样本及准确启动页诊断，含义与不变量见[设计](../design/la64-startup-pages.md)。

## 学校服务器定向回归

使用 `bash scripts/remote.sh la-ltp-startup-check`，`run.8A6bQMbu`，dirty 归档 SHA256 `1e7dd08b12dcef012de2417976ee9b6f3bb3f0dbd10189e24b48b9f3f847591d`，任务和取回均0。固定容器、nightly-2025-05-20、QEMU 10.0.2，8 CPU/16 GiB，离线非特权。

294 项宿主测试、RV/LA 默认及 contest Clippy、LA 用户保护/嵌套 trap/低窗 initrd、RV ABI 探针及双架构默认构建通过。`logs/la-high-user.neY6YAKL` 两个原创 ELF 只在零填充段长度上改变。1 GiB 下 288 页实际完成高地址 BSS 读写、brk、mmap、TID 和 fork 隔离。289 页在进入 U 态前拒绝。4 GiB 下 288 页 ELF 在 kernel leaf 冲突时仍拒绝，两个配置都帧/进程及最终命名空间堆平衡，原盘夹具摘要不变。正例的最大子进程帧差 311，发布采样最小余帧 260258，内核堆峰值 359776 B。一个刻意传坏 ctid 的错误按预期回滚，其他 fork 失败为零。

定向默认 RV SHA256 `d4ff912f865919447bd9aef65a321dad1c5bb8390d370186cce5f2225cc00ed3`，LA SHA256 `62120bf38c8ab799af10e181d446a2ff7debc83857cce3524f41ffc2c25086cf`。

## 原盘同批

`bash scripts/remote.sh ltp-la-core run.RDUEbjw6`，`run.TkLE9UK1`，dirty 归档 `0ab15d68e8b8d36444451d9a623fd32b0ba61d8c3204eb330e7da5819e297a83`，任务和取回均0。证据目录 `logs/remote/run.TkLE9UK1/logs/ltp-probe.9YNn0PEb/`。原盘压缩 SHA 和 raw SHA 均通过原入口校验。和前轮逐字节比较夹具的 runtime 文件哈希、符号链接清单及 boot-plan，全部相同，六个原 ELF 与库未替换。子集盘本轮前后 SHA `9e1e75d1eb32c60cac82cd52771afad543d6c869ff00cf33d3959db633044a22`。串口 SHA `324aaede341730b732e25c8796acbf19627d98e52858d932737c1be928ad0b2a`。实际 QEMU 探针内核 SHA `512877699fa266120dc40bf63332244428db6917612c918d17b0d418c7b4ade3`，恢复后的 RV/LA 默认产物与定向门逐字节相同。

| 原始 ELF | 起始总页 | TPASS / exit | 子进程及回收 | 单次最大 fork 帧差 | 发布采样最少空闲帧 | 内核堆峰值 B |
|---|---:|---|---|---:|---:|---:|
| musl exit01 | 276 | 1 / 0 | 1 / 2 | 298 | 260284 | 885072 |
| musl getpid01 | 275 | 100 / 0 | 101 / 102 | 298 | 259986 | 866640 |
| musl getppid01 | 275 | 1 / 0 | 1 / 2 | 298 | 260284 | 866384 |
| glibc exit01 | 143 | 1 / 0 | 1 / 2 | 688 | 259504 | 990192 |
| glibc getpid01 | 141 | 100 / 0 | 101 / 102 | 686 | 258822 | 951952 |
| glibc getppid01 | 141 | 1 / 0 | 1 / 2 | 686 | 259508 | 951600 |

204 条主体 TPASS，六项均正常退出且帧、任务和完整命名空间堆平衡。无 TFAIL/TBROK、用户故障、超时或 fork 失败。两套 exit01 未支持调用数为0，其余四项均 count=3、first=103、last=227，保留在原记录中。没有正式 LTP/平台得分裁定。原盘 FAT32 缺分区的旧证据保留，本轮只跑固定六项与定向回归，未跑全 LTP、原盘 basic 或 RV 原始 LTP。本地 29 项 Python 回归通过。

Codex 完成布局核算、预算调整、帧采样、正反例与服务器验收。未暂存、提交或推送。提交草案 `fix(elf): budget LA64 startup pages for original musl programs`。
