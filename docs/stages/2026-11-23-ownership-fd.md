# 接手复审、SIGPIPE纠正与LTP所有权/FD阶段

2026-11-23，Codex按用户指示接手Antigravity。HEAD仍为 `0b3a76ab3c44ed50772bc764e69a880fef6eaae8`，大量工作树/未跟踪成果保留，未暂存、commit或push。设计见[所有权/FD及复审边界](../design/ownership-fd.md)；本页的运行均是dirty源码归档，不把HEAD当被测完整版本。

## 独立核对与修正

直接阅读FP的整数/浮点布局、Rust计算汇编偏移、trap保存/恢复/清零、FS内核禁用与用户返回策略、fork复制、16KiB trap栈及用户探针；核对FP/ABI/pipe/process日志，独立计算Antigravity最终默认RV二进制SHA确为 `b5b8b32f8a03ba5503960557d08b46a71568327a83e3c9fdaa4c74a10d0dd117`。读取原LTP串口，确认musl exit01的实际TPASS/exit0、glibc exit01的TPASS/exit0及getrandom278回退，四项getpid/getppid仍在chown阻塞；没有仅依交接“全通过”接受完整Linux兼容。

发现并先修：blocked SIGPIPE只返回EPIPE而丢pending。新增真实队列、fork不继承pending、IGN丢弃pending、解除屏蔽前默认终止；caught handler没有信号帧时明确拒绝投递/解除屏蔽路径且保留状态，不再默认为致命或假称已交付。完整ABI用户反例覆盖三种情况，child7/reaped8；宿主反例覆盖mask错误回滚、一次消费、fork空pending。sigaction候选表只在oldact写回成功后发布。保留未实现的完整SIGCHLD/handler等语义。

另修文档不实表述：proc文本/节点内联不等于路径lookup零分配；resolve_target的临时Vec是fallible分配。meminfo为程序族FramePool快照，不是实时host数据。未因这项注释修订重跑无关测试。

## 源码快照和实际验证

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，服务器8CPU/16GiB/离线/非特权，nightly-2025-05-20、QEMU10.0.2；RV用户测试1GiB/smp1，原资产复用经SHA校验的run.adadeec1输入，不重播旧任务。

| 快照 / 归档SHA256 | 命令与结果 |
| --- | --- |
| run.85e67f89 / 199779b8706fac772c03373e06d56011a6e1259dc6e182d6fef090f953ed06e7 | 先独立修pending，abi-check：258宿主、默认/contest双Clippy、ABI/pipe/metadata/FD/FP/process实际探针、双构建通过。task/fetch0。 |
| run.a7ac9d92 / ec1a5e983e82e51267fba164c564c08fdd6a9f9f05308892d8e259a0fc6c3dbf | 所有权初版258宿主通过后Clippy拒绝ramfs.rs不再需要的`..Metadata::default()`，task2/fetch0。删冗余更新，不压警告，未运行新用户probe。 |
| run.bffb5bca / ac94d60ba13ba62af530f44d7721774588ff04cbf525f8757bbc751edaaa7773 | ownership-check：258宿主、默认/contest双Clippy，真实owner/ABI/pipe/FD探针、默认双构建通过。尚未含chmod，task/fetch0。 |
| run.85f416ae / 5b7da7ccb3180809dcdb7140a312ae99cd3fc72ce700fbdea824c5631dd8662c | 同六项原始LTP再探针：两exit01保持TPASS/exit0，四项越过chown后在chmod53 TBROK，观察完整，task/fetch0。 |
| run.d938b1bf / e6d370714784d2d79dc05dcb7e063acd6fcb5ed6e2f10ea9b5a396553ac27b75 | 增加真实chmod及caught-SIGPIPE显式拒绝用户反例，ownership-check全部通过，task/fetch0。随后进一步拒绝pending caught signal的虚假解除屏蔽。 |
| run.49153afd / 31943de1a0e6f1db482470b21cd9dc67e5e99897088e31bc5949de8c8c97bcf8 | 最终组合ownership-check：258宿主、默认/contest双Clippy、owner/ABI/pipe/FD/**FP**实际探针、默认双构建全部通过，task/fetch0。 |
| run.54275bc0 / 00e2694e62f3c2cdf3c2eab1851c3989a021c14be85a2a8e80eddb1756c12a03 | 最终LTP小批：两exit01保持TPASS/exit0，四项越过chown/chmod到框架MAP_SHARED结果区失败，task/fetch0；没有LTP正式判定或平台得分。 |
| run.e240d2e7 / a8bf4ca1ee25332ea4d3741229fdd62d5bdb57ff68d660893b1d91f07281ccdb | 收口原始basic盘：66实际程序尝试，58exit0/6非零退出/2fault，整盘不变、namespace heap完全回收；匹配原checker两组仍各25/6/1，task/fetch0，判定器返回1保留已知失败。 |

完整命令在每次logs/remote/&lt;run&gt;/run.txt，编译/检查task.log，原始用户日志在各probe目录。最新 `ownership-check` 是make check、RV/LA contest Clippy -D warnings、ownership/ABI/pipe/FD/FP探针、make all；之前多轮命令按其run.txt原文，不倒填后加的FP探针。新机制只选相关回归，原FP/ABI更早smoke成果保留，没机械重跑全smoke/全LTP。

## 实现与关键反例

- 174–177报告当前不可变root身份（无setuid/setgid）；RamFs uid/gid/mode真实可变，所有旧FD指向同inode，文件所有权不改变调用方身份。53/52改变mode，54/55改变owner，lower/proc始终EROFS。-1保留、setid位、删除后FD、同名新inode及坏指针/flag/FD反例均实跑。
- fchownat第5参数不是四参数FileRequest可容纳，现统一保留6个ABI整数参数。FileRequest最大事件断言仍通过，不改FP/整数寄存器汇编布局；standalone console与pipe创建保持正确形状。
- fcntl DUPFD/GETFD/SETFD/GETFL/SETFL/DUPFD_CLOEXEC真实使用FD池和description；minimum/最低空槽、fd本地CLOEXEC、fork共享status、access-mode保留、实际APPEND、pipe实际EAGAIN、未知mutableflag不变更状态均实跑。锁、ASYNC/DIRECT/NOATIME等拒绝，不以空成功让LTP继续。
- `run.49153afd/logs/ownership-probe.8PxtqUnt/serial.log`：真实owner probe exit0、unknown0、child1/reaped2、frames260935→260935、live0；临时FS元数据容量保留到namespace Drop，最终完整heap平衡。ABI probe在`logs/abi-probe.iKbdnMfV`，child7/reaped8/unknown0及相同帧守恒；不是逐程序heap完全相等的旧规则。
- 最终默认RV SHA `04b437a72b2fb47c3d19b5a57acc1dd707fbda3c6b23f42cf0ff3fb7a6d6a107`，与最终LTP任务恢复后默认产物独立比较相同。LTP实际probe内核为 `7b2ed936a9f846452aad0a1cc0a5b9f3655306be7e47c9e93f683ac19f5b4c41`，不要混用。

收口原盘日志在 `logs/remote/run.e240d2e7/logs/platform-probe.Bc5qR1dx/`，`adjudication-f3f7a335/summary.json` 由匹配4b40ee92源的原checker生成，未修改checker或重播旧任务。原盘SHA仍 `95973543db6b84a9a5e70f30da466ce292867aff5b689fb14c88dc9406e378b8`，默认RV与上述完整门/LTP恢复产物逐字节SHA相同；LA构建SHA `af6694966d6d20735174618ae9485f7632aad0038fc651cb8c5887ae04708344`，本轮没有LA用户运行或完整smoke重跑，不借用旧smoke描述为新检查。

## LTP真实结果与后续边界

`logs/remote/run.54275bc0/logs/ltp-probe.tyfBJdXa/summary.json`，subset盘前后SHA同为 `dc3b6a0bce4ffe9efaca54ad6b396178edec1384e7baf1b8d243d4585d790b40`，integrity_problems=[]。输入仍是原始pre-20250615六个未改ELF与明确记录的库/子集环境，源ref4b40ee92，argv/cwd/配置及输入SHA完整留存；不是官网全环境。原盘压缩资产SHA与先前固定值相同，未新增源码内核依赖或重编测试。

| 程序 | 最终观察 | unknown |
| --- | --- | --- |
| musl exit01 | exit0，TPASS | 0 |
| glibc exit01 | exit0，TPASS | 1次278 getrandom，libc回退 |
| musl getpid01/getppid01 | exit2，tst_test.c:120 TBROK：4096B、fd3、MAP_SHARED映射EOPNOTSUPP | 0 |
| glibc getpid01/getppid01 | 同一MAP_SHARED框架结果区阻塞 | 1次278，libc回退 |

观察器仍not_adjudicated、ltp_pass_count=null；unknown0不是完整兼容，两个TPASS不移作官网分数。下一聚焦阶段应实现有所有权依据的共享页/文件backing和fork继承、失效/回收/EOF/截断边界，再重跑同六项；不得把MAP_SHARED当私有拷贝或针对LTP名返回常量。后续可能需要真实pid allocator导出的proc/sys/kernel/pid_max、getrandom、exec等，以实际新日志决定。LA用户/PCI、完整信号、共享线程仍未实现。

本阶段Codex完成接手审查、修正与增量实现/测试/文档，Antigravity的FP/ABI贡献按原阶段保留，不归为Codex或开发者独立原创。原始日志、二进制、私有配置不入Git。Git仍未经本阶段范围授权；可拟分为pending-signal修正、metadata/fcntl功能和相应probe/文档提交，验证属于组合dirty快照，不伪称中间commit独立通过。

提交草案（不执行）：

```text
fix(task): retain blocked SIGPIPE until a supported disposition is delivered

Queue generated SIGPIPE across masking, drop ignored pending signals and
keep child pending sets empty on fork. Deliver default termination before
user reentry. Reject caught delivery/unmask paths requiring missing signal
frames instead of pretending success or silently applying default death.
Publish lazily allocated action tables only after old-action copyout.

Validation: initial full ABI/FP/process gate run.85e67f89 and final combined
run.49153afd passed real unmask/default/ignore/unsupported-handler probes.
Full async handlers, rt_sigreturn and SIGCHLD reaping semantics remain absent.
Codex reviewed Antigravity's implementation and wrote this correction,
tests and documentation; no developer-independent authorship claim.
```

```text
feat(fs): implement bounded ownership, mode and descriptor control

Expose immutable root credentials and mutate actual RAM uid/gid/mode while
preserving inode/FD lifetimes and lower/proc read-only behavior. Carry six
ABI file arguments for fchownat. Add minimum-fd duplicates, local CLOEXEC
and shared append/nonblocking flags with explicit unsupported operations.

Validation: run.49153afd passed 258 host tests, dual default/contest Clippy,
owner/ABI/pipe/FD/FP user probes and dual builds. Original raw basic remains
25/32 per RV group at run.e240d2e7. The same six LTP ELFs advance from chown
and chmod to real MAP_SHARED framework failure; two exit01 TPASS/exit0
observations retained, no formal LTP/platform score claimed.
Preserve the first needless-struct-update Clippy failure and all logs.
No non-root credential transitions, full permissions, locks, shared mapping
or LA user execution implied. Codex implemented, reviewed and documented.
```
