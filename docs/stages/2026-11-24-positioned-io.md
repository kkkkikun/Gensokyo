# 2026-11-24 positioned IO阶段（已验收，未提交）

从提交整理后的main@00cb4ef21366f6438074d85607ccadb671dd72e5接手，初始index/工作区干净。前次commit授权已用于14个本地提交，不自动延伸到本阶段；本轮自主实现/审查/测试/文档，未暂存/commit/push/提交平台，未使用MiniMax/旧heartbeat。

## 目标与设计理由

basic剩mount/umount的原源要求/dev/vda2+vfat，不以现有ext4/RAM overlay伪造挂载成功。本轮先在原盘已有ELF中选pread01/02、pwrite01/02×两libc，实证新阻塞并补共同机制。通用位置IO使用真实read_at/write_at、共享偏移不变；失败copyin/输出预检和有界短IO、管道错误与Linux append差异见[设计](../design/positioned-io.md)。不复制Linux/LTP源码，不引入依赖。

## 环境、入口与基线

学校服务器固定镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2，guest1GiB/smp1。固定ltp-positioned为bash scripts/ltp-probe.sh positioned，profile仅4个case≤8界限，资产run.adadeec1只复用已校验原输入。

run.114719ae/logs/ltp-probe.LXVRcsVP/summary.json基线实际8项全部失败，资源平衡/integrity[]，task/fetch0只是观察完整：
- 两pread01在setup的pwrite(...,1024,0) TBROK ENOSYS38，未到主体；两pwrite01在主体pwrite TBROK ENOSYS。
- 两pread02三条TFAIL（ESPIPE/EINVAL/EISDIR均得到ENOSYS）；两pwrite02五条TFAIL（ESPIPE/EINVAL/EBADF/EFAULT得到ENOSYS）。
- 未因exit/CLI成功或日志齐全宣称通过。原ELF和运行库未改写；原库/lib别名与128MiB子集是明确probe适配，不是完整官网环境。

positioned-check固定make check、contest RV/LA Clippy、positioned/writable/shared/FD/pipe用户探针和make all。run.2993c68c第一版282 host/四Clippy及所有上述探针/双构建通过、task/fetch0。随后源审Linux rw_verify_area发现需要在有界短IO/EOF之前拒绝offset+请求count越signed64，补guard及signed上界/零长/SSIZE反例；第一版不冒充最终被测代码。

## 最终源码与定位小批结果

| run | dirty源码归档SHA256 | 结果 |
|---|---|---|
| run.114719ae | 78cd9630fb4aed065ddbbb30455a50a3f25824cce01bc3829157e5798e3ccc7d | 无67/68基线，8项全部TFAIL/TBROK，资源平衡，task/fetch0 |
| run.2993c68c | 7175ef3ca8e7dab8fae7e92be7bb00e58eb2f5279a5d075414f76539321fe903 | 第一版阶段门通过，尚无signed range guard，task/fetch0 |
| run.4efad126 | 6f2647d2798c01358a06917ae09d2ec5902c27d3e45a15263228488cfceb1d57 | 最终guard版282 host/四Clippy与定位/旧write共享FD/管道相关门及双构建通过，task/fetch0 |
| run.fbf23279 | bfe05366e7ff6686371abf75afd9bf0f8d9fd3ecb6225b4f516fd124c8a9d2da | 8原ELF全部主体TPASS/exit0，资源平衡/integrity[]，task/fetch0 |

最终定位probe在logs/positioned-probe.OiMIc1mh：四完成marker各1、exit0/unknown0、children1/reaped2，frames260924→260924/live0、peak326768；程序退出后RAM文件容量/索引保留至namespace，完整HeapStats最终相等，不能写成逐程序heap完全相等。相关日志：writable-probe.2Y0u1Kpn、shared-probe.BlsPrv7e、fd-probe.OQlZ4CPz、pipe-probe.xoD64sWX（含真实全阻塞超时与回收）。

logs/ltp-probe.KczYUOjR的实际主体日志：

| case | musl | glibc |
|---|---|---|
| pread01 | TPASS1/exit0，按不同位置读取后原游标未变 | 同左 |
| pread02 | TPASS3/exit0，ESPIPE/EINVAL/EISDIR正确 | 同左 |
| pwrite01 | TPASS1/exit0，实际文件内容/游标核验 | 同左 |
| pwrite02 | TPASS5/exit0，管道/负位置/无效及只读FD/坏buf错误正确 | 同左 |

共20条主体TPASS消息、8个不同原ELF路径，均unknown count3/first103/last227，保留未支持项；仍ltp_verdict=not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false。不是正式LTP或官网计分。subset盘前后7a95911f0012981e984bb5efc03ae0b06fe45b657bc3b328c9753ce279ac965c，临时probe内核943b0f398782b697b635933708d741c3a20d5c07701a2217c38a72870f415b72，与恢复默认产物区分。

两最终run默认RV a6e7464a7d20dd27de1f312b39a7206884bbcb38544b1bb50613e98b03d64f8d、LA a3461e013eb5a99144d3ec48afa5c947587318f24b856a833f9b305864998293分别独立比较一致；之后内核实现冻结，仅文档修订。已恢复默认boot-plan，未把probe盘/内核冒充默认产物。

## 自有证据与收口门

positioned.c原始自有raw ABI：seek2后dup、显式读写核字节且两FD offset保持2；稀疏写offset10与真实零洞；只读/只写/坏FD/负偏移优先；管道错误方向/零长ESPIPE且原管道字节仍可读；append写EOF且其f_pos保留1；原磁盘sample定位读且offset0。跨页PROT_NONE输出预检保留前2B哨兵，输入fault后原文件4B不变；6000请求合法短4096，fork子定位写内容共享而原游标不变，结束检查帧/任务与namespace完整heap。

最终guard版run.4efad126阶段门已通过，task/fetch0；原LTP定位小批run.fbf23279已收齐，实际结果见上表。归档、实际产物与收口如下；第一版和最终guard版不混作同一版本。不运行全LTP、不修改官方ELF/checker；LA用户/PCI与known NX XFAIL旧边界保持。

## core与原basic里程碑收口

- run.e3fe2182（归档9585175c71d7dfab4136f1da669f3d70ac0e8b582c02f84ad350db5da7ae6818，task/fetch0）：logs/ltp-probe.Ae7DPaCU六原core均exit0/主体TPASS，两getpid各100，其余各1；exit两项unknown0、其他count3/first103/last227，balanced全部true/integrity[]。subset盘前后726cb8bfe2c6aca01c681bf7c8d5195fe80fa15ae2bc070402914d331dec2402；使用与定位批相同的probe内核943b0f398782b697b635933708d741c3a20d5c07701a2217c38a72870f415b72，因为目录boot-plan相同、实际提取ELF不同，不是回放旧运行。
- run.c5e9e64b（归档f14b51e7c7d2d593acabde99f3da72d8d5dabaa9953c2bcad04723f61492c74f，task/fetch0）：logs/platform-probe.QRE4KBju原66尝试64exit0/2非零，无fault/timeout/reject、integrity[]，逐程序资源平衡且完整namespace heap回收，原盘SHA前后不变。
- 本地命令python -X utf8 scripts/adjudicate-platform-basic.py logs/remote/run.c5e9e64b/logs/platform-probe.QRE4KBju/summary.json tests-artifacts/platform-source-pre-20250615，匹配source/checker HEAD4b40ee92e8b594fb20e3957ebc2f79ad43aca538；adjudication-8fbe08ac两组各30通过/2失败，保持上轮30/32，execve/times继续accepted，剩mount/umount（raw40）。判定器exit1是保留失败，不是运输失败，不是官网成绩。
- 原压缩资产SHA2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087、raw4GiB 95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8；所有LTP临时subset与库映射差异明确，未改官方ELF/源checker。

最终阶段门、定位LTP、core、原盘四run独立恢复默认RV/LA产物SHA全部一致，分别a6e7464a7d20dd27de1f312b39a7206884bbcb38544b1bb50613e98b03d64f8d / a3461e013eb5a99144d3ec48afa5c947587318f24b856a833f9b305864998293。源码冻结后只修订文档。WSL Python29全过（logs/positioned-regression.log），shell语法/新checker AST/文档链接与diff whitespace检查通过；没有重复无关的全smoke或全LTP。

本轮新8原ELF+core6为14条实际复测路径；random10沿前序NOFILE历史结果，本轮未跑。累计历史观察24不同原ELF路径不是同一快照全部24复测，更不是平台得分。LA只有公共构建边界，用户/PCI及known NX XFAIL不变。所有本地/远程任务结束、lease均已清理，无待恢复/人工输入；HEAD保持00cb4ef…、index空，未提交或推送本轮改动。

## 提交草案

feat(fs): support positioned reads and writes without moving file offsets

正文应说明真实后端位置、f_pos不变、Linux append差异、错误及有界copy、实际自有/原始用例证据与精度/功能限制，披露Codex实现/审查/验证/文档。未获本阶段范围授权，不暂存或commit。
