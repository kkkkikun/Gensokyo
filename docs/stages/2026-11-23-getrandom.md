# 2026-11-23 getrandom与原LTP小批扩展

Codex在同一main工作树接手，HEAD仍0b3a76ab3c44ed50772bc764e69a880fef6eaae8，暂存区为空。所有下列run均dirty源码归档，不能由HEAD冒充被测版本。无git add/commit/push/平台提交，无旧AgentHub/MiniMax。

## 接手复审：直接观察与前序边界

实际审查Antigravity的prepare_image/run_image/PreparedImage、disk_elf按值Vec传递、Program自有segments/interpreter Vec（没有原ELF引用）、映射/重叠/页数/stack/auxv及错误RAII。主bytes映射后drop，再读PT_INTERP，解释器局部作用域映射后drop，Program在构造栈后drop，PreparedImage只拥有Space和入口/栈/资源计数，源码与生命周期论证一致。OOM分型把table元数据与物理frame区分；heap min_free不进入HeapStats等值回收口径；ForkFailures只保留copy值且运行后输出，不穿透user borrow。

直接重算六最终run.BXyROK3s/kFbpuZ8A/Yi3oFlh7/mrsb8Lju/f3886909/d5102f17的默认RV/LA二进制SHA，全部与交接值d01a7b2…/72760cc…一致。直接读取run.dbecaa2c原musl getpid01：vm-metadata1、fail-free19936/fail-largest12432、物理free260408、peak2091504；对照run.f3886909已为101child/102reaped且peak956480。没有将这些结果写成Codex新运行或独立开发者掌握。上一阶段266/六LTP与basic28/4证据保留。修正user_elf关于“初始root无parent”的过时注释，行为仍为真实kernel supervisor。

## 选择、实现与边界

glibc曾实际278回退；已有trusted boot ChaCha流，因此选有界getrandom，先用新random profile实测01–05，而非无依据堆syscall空实现。设计/unsafe/ownership/替代方案见[设计](../design/getrandom.md)。核心是global stream非fork克隆、256B固定scratch与短读、ready小读完整、正确flag/地址/前缀错误、无seed真实等待/kill/预算、fill耗尽原子性，日志不输出随机值/key。无初始化熵时INSECURE明确95，不伪造时钟/地址fallback；无reseed/完整熵池/全信号/LA用户声明。

## 环境、运行与失败保留

固定学校镜像docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58，8CPU/16GiB/offline/非特权，nightly2025-05-20、QEMU10.0.2，guest1GiB/smp1。服务器任务串行。native入口仍既有私有配置，-AssetRun run.adadeec1只复用校验资产，不重播任务。

本地新增ValidateSet时曾漏一个引号，PowerShell在执行运输前解析失败；没有生成远端run或不确定delivery。已修正后正常投递run.6ce9e794。此错误不伪装成内核失败。原LTP所有TCONF/TFAIL/TBROK仍保留。

| run | 源码归档SHA256 | 结果 |
|---|---|---|
| run.6ce9e794 | e491e59fc5005d252fe78c4cca103fdd6572a5b34974fea7be943fcd4ee12bbc | 仅扩展profile的旧kernel基线：十项实际执行，01–03两libc TCONF278，05 TFAIL errno，04 NOFILE setup TBROK，integrity[] |
| run.0d4e1ae0 | b7298033e2e6de4fb81239a6681ae9f04fb82c54290406fa1b7100b53067e979 | 271host、默认/contest双Clippy，random/ABI+ELF-lifetime/job/FP及默认双构建，task/fetch0 |
| run.e0befe20 | 0e16187a3a6101444e68e92c1f3638483d2a9b803cd3a3b5cdc0bf689abea838 | 原basic盘66尝试62exit0/4非零，原checker两组28/4保持，task/fetch0、判定器exit1保留失败 |
| run.ad99915c | f29f3c5c274512d6977920ab58e63e173d30f3a4b96d0026e938966bd46fcddb | 原core六项继续exit0/主体TPASS，两getpid各100；glibc exit01 unknown降0、其他glibc278回退消失，integrity[] |
| run.4edfd89c | 81b770d015ec3df7fc9b6991533744081280bb7b7637f5c134fb8ec45e241893 | 十原getrandom观察8项TPASS/exit0，04两libc仍setrlimit EPERM，全部资源平衡、integrity[]；task/fetch0非全LTP通过 |

random-check固定命令为make check、contest RV/LA Clippy、random-probe.sh、abi-probe.sh、job-probe.sh、fp-probe.sh、make all。5新增host测试为混合大小counter边界与四个copy/flags/等待策略反例，总271。Windows本地Python29项中3项平台skip，随后WSL Linux同树29项全部通过（logs/getrandom-regression.log），未借skip当通过。

## 实际用户反例与回收

run.0d4e1ae0/logs/random-probe.I5ToKAQH：

- seeded.serial.log实际ready=true；flags、zero、<=256完整/large短读、不覆盖相邻bytes、跨页完整和hole前缀、RO/PROT_NONE/kernel/overflow拒绝，fork父子经pipe比较、占满128FD仍读random通过。只打印marker不打印字节；比较不同输出是反例检查，不是统计随机质量证明。
- unseeded.serial.log实际ready=false（QEMU生成同布局DTB后scrub/rename rng-seed，-dtb自定义输入，seed值不打印）。普通child read确实阻塞到SIGKILL，wait9后回收；独立b_wait进入read后只由原Family deadline终止（deadline51580825/observed51580849），随后c_after继续并验证NONBLOCK EAGAIN。没有给unseeded普通请求偷偷返回EAGAIN或固定数据。
- 四个程序逐项frame/user-ID/完整heap守恒，最终namespace完整HeapStats balanced=true；no-seed只是自有反例，非官网环境。
- ABI nFTWkIa7含原953896B ELF/36常驻子反例，job rYj5r4zX和FP MfR6R1qG通过，保留tid-fault1等故意失败，不以随机接口测试替代关键调用路径回归。LA仅构建公共库，known NX XFAIL原边界不变，本阶段未全smoke。

## 原随机测例前后对照

原压缩盘2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087、4GiB盘95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8；release pre-20250615/source4b40ee92。仍原ELF/库字节，128MiB subset、记录的/lib别名与临时boot-plan，非完整官网环境。

基线logs/remote/run.6ce9e794/logs/ltp-probe.xhn4QHwi与修后run.4edfd89c/logs/ltp-probe.Cg0fYr1n/summary.json：

| case×两libc | 基线 | 修后 |
|---|---|---|
| getrandom01 | TCONF278/exit32 | 每项4条TPASS（NULL请求真实EFAULT），exit0 |
| getrandom02 | TCONF278/exit32 | 每项4条TPASS，真实返回64B，exit0 |
| getrandom03 | TCONF278/exit32 | 每项9条TPASS，1/2/3/7/8/15/22/64/127B精确长度，exit0 |
| getrandom04 | setrlimit NOFILE EPERM，exit2 | 同一setup TBROK，未进入getrandom主体 |
| getrandom05 | errno TFAIL/exit1 | 每项2条TPASS，真实EFAULT/EINVAL，exit0 |

修后random实际probe kernel SHA83ce9c237ff20a0ec2aaf3ef612ccca2358e90b6659c9cb7d0701705414c756d，subset盘前后同afd1cdb2f2439aa81d6331b1a49c4b9ff47f58855bb25e187002dcf1a233c0e5。基线默认RV SHA经独立重算仍d01a7b2bfd61b89577da53732e2b93f8850a903d8c699d5667683cd33bbee6e4，证明确实是前序kernel加新测试选择，而不是另一个实现。

十项都记录，38条主体TPASS来自8项exit0；不能把04省略或当通过。修后unknown均3/first103/last227，278回退已消除，但setitimer/cleanup未知未抹去。观察器仍not_adjudicated/ltp_pass_count=null/platform_score_confirmed=false。LTP02无entropy_avail时自行用64B；未伪造/proc entropy计数或修改LTP代码。

## 核心六项/原basic收口与下一阶段

run.ad99915c/logs/ltp-probe.WziHeUmO/summary.json：core六项全部exited0且主体TPASS，两getpid各100条、两getppid与两exit各1条。两个exit均unknown0；其余四项均unknown3/103/227，glibc278回退消失。六项balanced_resources=true、integrity[]，依然not_adjudicated，不作LTP/官网分数。原盘run.e0befe20/logs/platform-probe.wyLffOaZ：66尝试62exit0/4非零，无fault/timeout/reject，66资源记录均balanced，两个group完整、原盘SHA不变、integrity[]，最终namespace完整heap balanced=true。

本地`python -X utf8 scripts/adjudicate-platform-basic.py logs/remote/run.e0befe20/logs/platform-probe.wyLffOaZ/summary.json tests-artifacts/platform-source-pre-20250615`核对原checker HEAD4b40ee92，adjudication-c42daa0c/summary.json两组各28 passed/4 failed（execve/mount/times/umount），无回退。判定器exit1保留失败，不当作全通过或官网分数。

random-check/random LTP/core LTP/原盘四run的默认二进制独立计算SHA完全相同：RV005bff80b644787afb51a48ba9435ceaf544fb3f18b0210a93dd69082e3f3bfa，LA2f9d8e4a232a027f15d661948c8c33b4b11baf791bb741bbd64a2798d060cfea。所有服务器与本地裁定任务已结束，无在途任务；最后仅文档增补。下一合理机制是实际每进程NOFILE软/硬限制与fork继承、描述符分配约束，使04能进入主体；不能只令setrlimit返回0。basic剩execve/mount/times/umount、LA用户/PCI与全信号仍未解决，按实际日志继续。

提交草案（未授权）：`feat(random): serve bounded getrandom from the trusted boot stream`。正文应含真实global流/耗尽与copy原子边界、无seed等待与清理、原LTP profile和正反例、实际通过及04/unknown/LA限制，披露Codex实现/审查/文档和Antigravity前序生命周期贡献，未复制外部实现。具体范围用户确认前不暂存/commit/push。
