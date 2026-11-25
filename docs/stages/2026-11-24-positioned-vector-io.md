# 2026-11-24 定位向量 IO（已验收，未提交）

## 问题、取舍与变更

同一工作区 main@00cb4ef21366f6438074d85607ccadb671dd72e5，接手时保留上轮pread/pwrite未提交实现/文档。index空；本轮用户授权自主继续，不包含git add/commit/push/平台提交。未恢复MiniMax/heartbeat、未委派子agent、未改原始ELF或全局环境。

选preadv01/02、pwritev01/02×musl/glibc，先实测raw69/70共同缺口，补通用定位向量IO。入口/不变量与替代取舍见[设计](../design/positioned-vector-io.md)：读取先保存最多1024个描述，防copyout覆盖原iov表；写只校验冻结表再复用既有writev，不分配不必要快照；显式位置不动共享f_pos，不临时seek；4096B短传输与前缀错误，既有append和实际后端字节保持。无unsafe/Context/页表/新FD；生命周期在内核root单hart服务内RAII结束。LA仅公共构建/Clippy，用户/PCI及known NX XFAIL未新增验证。

## 环境与复现

学校固定docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，8CPU/16GiB/offline/非特权，nightly2025-05-20/QEMU10.0.2；guest1GiB/smp1/RV MMIO。沿scripts/remote-native.ps1固定任务入口（临时副本+实际UNC ProjectPath），和remote.sh等价固定命令；有资产的任务用-AssetRun run.adadeec1，只复用校验输入，不回放运行。无安装/拉镜像/凭据输出/证据清理。

- ltp-positioned-vector：bash scripts/ltp-probe.sh positioned-vector；manifest四case≤8界限，单程序5s，原ELF/库bytes不改，128MiB subset和/lib别名适配明确记录。原压缩SHA2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087、raw4GiB SHA95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8；release pre-20250615/source_ref4b40ee92e8b594fb20e3957ebc2f79ad43aca538。
- positioned-vector-check：make check（fmt/282 host/默认RV+LA Clippy）、contest RV+LA Clippy -D warnings、bash scripts/positioned-vector-probe.sh、positioned-probe.sh、writable-probe.sh、make all。没有重跑与隔离新增分支无关的完整basic/全LTP/全smoke。
- 本地WSL python3 -m unittest discover -s tests/regression：29全过，logs/positioned-vector-regression-wsl.log；Windows同命令29项3skip，另存logs/positioned-vector-regression.log，不把skip冒充执行。shell语法/diff检查另验。

## 基线、反证与源码版本

| run | dirty源码归档SHA256 | 实际结果 |
|---|---|---|
| run.71274b0a | cc34b5fb07b745b10c8de900f536cd95ce0703e27ef269cc95021ef56e6c115c | logs/ltp-probe.Yrwtv92w：8个原ELF均Exited(1)，共42 TFAIL，69/70 ENOSYS；资源均平衡/integrity[]，task/fetch0只表示完整观察 |
| run.cc6c0574 | 24fa7453076ce203423cdecd562bb6acbc8759ea6494b021b04705857e0d16b2 | 第一版定向/相关门及双构建通过，尚有写侧冗余Vec |
| run.08810d09 | 42cdb7d7702f5479a55aa62ab75f7699ef60ac537943e4b5481cc472d661c0d1 | 第一版原8 ELF共42主体TPASS/exit0，资源均平衡/integrity[]，不可代替最终优化版测试 |
| run.565ce6ed | 4ff3e6c36ab9114165b24ff6e4598f5b5d7458ff19afa51d038159cdd3bb6e8a | 最终无写快照版定向/相关门及双构建通过，task/fetch0 |

baseline preadv01/02每libc3/8 TFAIL，pwritev01/02每libc3/7 TFAIL。现代harness原有103/227未知仍保留，baseline unknown计数随case3/8调用增至6/11，不能称仅凭first/last可列全unsupported。第一版定位向量主体42条TPASS逐个与原serial核对，无TFAIL/TBROK；8项均unknown3/first103/last227。ltp_verdict=not_adjudicated、ltp_pass_count=null、platform_score_confirmed=false，CLI0不是官网分数。

第一版subset SHA前后a95c2bdbb89ba2248a49d3b1df9f0d1798afe9c4f1deb304697552d7caac0094，baseline前后7f39515e0c690f438d4cf4c9e3f5b11fc12abb38573c733b7fab96b1c65717f0。两个实际独立生成文件系统非同盘回放，原ELF/库清单有逐文件hash，不用subset差异掩盖原输入变化。

## 自有探针与架构验收

最终logs/positioned-vector-probe.LZZg6sFy四marker各一次，exit0/unknown0、children1/reaped2、frames260924→260924/live0，heap peak327024，完整namespace HeapStats严格相等。程序结束时RAM文件容量保留至namespace（nodes5/file-capacity4108），不能说逐程序heap立即完全相等。旧标量logs/positioned-probe.7EPJcTTE与可写logs/writable-probe.Icnqcn5G均通过。

探针从本项目positioned.c扩展，不是官方计分：三向量含零长坏base、实际字节/零洞/dup/fork游标不变、只读只写/负位置/目录/管道ESPIPE无副作用、Linux append、真实Disk read_at。新增首向量读写1字节后次向量fault返回1，读向量覆盖后续iov.base仍能把第二段写到snapshot原地址，iovcnt0不访问表、1025/负计数拒绝、总长溢出/非法表/offset范围拒绝、1024空表、非零a4不误拼接位置、同向量跨页PROT_NONE预检不修改哨兵/文件、6000请求合法短4096。

复审选择：不临时seek，避免共享FD/fork路径污染；读取快照是必要所有权副本，写快照不必要，第一版通过后删去以免额外16KiB堆负担；旧write/writev不重构，仅扩识别70，pipe仍只接63/64/66。后端调用不重入FD池；table冻结假设不延伸至SMP/共享活动mm。无readv/v2/RWF/O_DIRECT或设备/磁盘写新能力；多重非法输入优先级/MAX_RW_COUNT截断/逐页fault精确行为不完整。

最终定向门恢复默认RV SHA8bfcc238fe189a49df4436811a8089aeabf4614b5f74e40b76dc942df353b693，LA a3461e013eb5a99144d3ec48afa5c947587318f24b856a833f9b305864998293（LA路径未启用新增RV行为）。第一版RV de013f1dc7fcebbb5747d04f9b3721663757ac562d3953b9c414fd70f7170356单列，不能当最终产物。实现此后冻结，只继续最终原批/core与文档收口。

## 最终原批与回归

最终原批run.6aca83d6（dirty归档6b01304595fd30a1bc437e4f0d68bb103305bc7adf3b209de75644936b997241，task/fetch0），logs/ltp-probe.LLC8K93g：8原ELF逐项exit0/资源平衡；preadv01每libc3条TPASS、preadv02各8、pwritev01各3、pwritev02各7，总42条。独立核对原serial无TFAIL/TBROK，与summary一致，integrity_problems=[]；均unknown count3/first103/last227，正式裁定空值保留。

最终subset前后4b051ad791ad21d92603a21b6788d3a50bf9fb5341d0b440710a1e71df4925a6，实际临时probe RV kernel76c482066b9d9c192c72eb54c3e843c5de5accfe1fae26a4fc65cc669dd046ea；恢复默认RV/LA与最终定向门hash一致。单列probe/default不冒充同一产物，所有ELF/运行库hash清单和适配留存。

core run.395950d4（dirty归档2cab6ac7313c7b3c7b3d7f651c066aabf6ee7e3950fe755e8eabb6ac7953c7a7，task/fetch0），logs/ltp-probe.DOmaEbT9：6原ELF全部主体TPASS/exit0，exit01每组1条（旧式TPASS空格冒号）、getpid01每组100、getppid01每组1；原serial同时核对新/旧消息格式，无TFAIL/TBROK，balanced全部true/integrity[]。exit unknown0，其他3/103/227。subset前后5c211352f2cfee967858a23c65dfea83f9d0f77a79194be3525fecb0168dec16，实际probe内核与新批同为76c482066b9d9c192c72eb54c3e843c5de5accfe1fae26a4fc65cc669dd046ea；独立执行、不同subset，不是回放。

最终三run（定向门/新批/core）恢复默认RV/LA分别独立一致。之后只有文档改动；不能把00cb4ef提交当dirty被测快照。所有任务已结束，私有临时lease均清理，无进行中或待恢复。

本轮实际复测14条原ELF路径；前序random10和标量positioned8沿历史结果未在本轮重跑，累计历史32不同路径，不等于同一最新快照全部32项复测。本轮不重跑原basic；最新30/32×2为前轮run.c5e9e64b/adjudication-8fbe08ac历史结果，mount/umount仍未实现。不得将这一历史basic值称为本轮新快照实测。

## 提交草案

feat(fs): support positioned vector IO with isolated file offsets

正文说明snapshot防用户表别名、写复用及无额外快照、前缀错误/有界IO、实际原始8项及相关门/未执行范围，披露Codex设计/实现/审查/验证/文档与前序贡献。不暂存或commit，本轮无新范围授权。

本地收口：WSL Python29全过、shell语法、Python AST、PowerShell ParseFile（实际ProviderPath）、新文档相对链接与git diff --check通过；index空。未执行平台评测、全LTP/全smoke、LA用户/PCI回归，旧LA NX XFAIL保留。
