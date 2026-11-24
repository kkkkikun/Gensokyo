# 受信启动熵与 AT_RANDOM

2026-11-23扩展见[getrandom](getrandom.md)：startup与syscall同流，原“无getrandom接口/16B永远对齐”的边界已更新；fill现在先检查总剩余容量。没有新增弱熵fallback或复制进程随机状态。原启动阶段实证保留。


2026-11-20。匿名mmap让真实解释器越过初始TLS分配后，原盘66项在PC0x2001330a/stval1发生用户load fault；未知96/99不能直接当根因。直接反汇编原始137216B解释器，故障指令从a5+1读取字节，前面从其全局状态取a5；结合GLIBC2.35的Linux dl-osinfo.h可见stack/pointer guard无条件读取dl_random的16字节。旧实现故意不提供AT_RANDOM，实际不满足此Linux解释器ABI，须补真实数据来源，不能删解释器或用固定/时间戳填充绕过。

## 平台输入与私有派生

直接读取QEMU v10.0.2 hw/riscv/virt.c：create_fdt通过qemu_guest_getrandom_nofail生成32字节，放在/chosen/rng-seed。固定QEMU正常启动未使用确定性seed/replay参数；本实现信任该平台/固件输入，不独立证明宿主熵池或恶意固件的质量，其他板/重播环境须重新验证。

DTB解析只接收顶层chosen的32..256字节、有界唯一rng-seed，采用前32字节作key material；重复/短/过长明确拒绝。Seed无Clone，BootInfo不再Clone，Debug仅redacted，主入口take后初始化私有流，不打印seed。FDT本身仍在kernel-only保留内存中，并未声称清除了固件/编译器可能的所有临时副本。

library random.rs以RFC8439 ChaCha20标准block构造字节流，固定nonce0只在每boot使用独立秘密key的前提下成立；每次exec从同一私有流取不重叠16B，不将整个seed直接交给用户。核心用RFC block已知向量与分块/计数耗尽测试，计数不回绕；不是用差异/频率自测宣称随机质量，也没有密码学独立审计、重播安全、周期重播种、完整Linux熵池/getrandom或多租户生产安全声明。后续需扩熵源/重播种时复审这个信任边界。

全局状态仅由Acquire/Release保护的短借用访问，失败/重入返回不可用，无旋转IRQ死锁；不返回key/state引用。Seed和生成器拥有状态在Drop中volatile清理，输出缓存已使用部分清零；不保证编译器/栈上所有历史副本擦除。无时钟、地址、固定key或不安全fallback。源不存在时解释器装载失败，不能声称提供了随机。

## 栈布局

新增startup_layout_aux_data：在auxv与argv0之间、SP之上预留16B，防止解释器最先压栈覆盖数据。AT_RANDOM25指向该真实用户缓冲，AT_NULL完整终止，argc/argv/env/其他auxv和16B SP对齐保持。随机值本身不进串口/日志；独立PIC解释器仅检查指针在向量之后/字符串之前且16B可读，不以非零或固定期待值测试随机内容。

这只修复启动向量/guard输入；set_tid_address96、set_robust_list99及其他进程/线程语义仍须按实际需求独立实现，不把未知调用与空指针故障混淆。原盘是否进入main/通过须下一次实跑，源夹具19/32不能替代。

## 失败与当前验证

原始解释器分析run.6b805071执行成功，但mktemp目录未chmod导致外层SSH用户find打包拒绝；原task.status0、driver原文/不完整result保留。使用同run RecoverRun+RepackEvidence，仅在固定无网络/8CPU16GiB镜像内只读挂载原run重新打包regular evidence，不执行原分析/改连接权限；取回成功。修正新脚本创建目录为755，恢复不重放原task。

首轮新代码宿主通过后，默认无ELF构建Clippy拒绝未用startup_bytes；按实际调用feature收窄cfg，而非关闭检查。最终相关检查/原盘结果待真实回收后追加。源码原件、SHA/快照/贡献说明与本阶段结果同步维护，原始日志/种子/二进制不入Git；Codex直接实现和定稿，开发者独立掌握程度未验证，未暂存提交。

最终相关检查run.2d9acdb9/归档 `4a6a5c227138b589b97645b128e9e4c62b1196dec4896f1f1fe5d49ed413c9d6`：230宿主（RFC vector/stream exhaustion、DTB边界/重复/Debug redaction）、Clippy/默认双构建、原user/nested/VM/chain/进程/恢复/metadata/FD全部定向门通过，源夹具19/32未伪造全绿，task1/fetch0。实际QEMU打印ready=true，toy解释器访问位于SP之上、argv0之前的16B；不打印随机内容。

真实原盘run.4cc0636b/归档 `29dc4445e8053241928546169a0ba20b0fb0e73d3c0743732776d3f6a46535dd`用同一d83a77aa…RV二进制，原空指针fault消失，50 exit0/14失败退出/2fault（包含两个辅助程序），66资源平衡；匹配tag checker每组19接受，但unknown96/99使工程状态仍unsupported。不是全部基本用例通过、密码学质量审计或平台成绩。源码/判断/原始失败分列，见../platform-image-audit.md。

提交草案仅文字：

```text
feat(boot): provide seeded per-exec AT_RANDOM startup bytes

Consume opaque unique bounded chosen/rng-seed; hide Debug data and prevent
BootInfo/seed cloning. Derive nonoverlapping startup bytes from an RFC8439
ChaCha20 stream and place the buffer above SP with a checked AT_RANDOM pair.
Never substitute clock/address/fixed bytes; fail on missing entropy for an
interpreter. Preserve original analysis evidence through readonly repacking.

Validation: RFC vector, streaming/exhaustion, DTB/redaction/layout tests;
230-host related regression and actual QEMU entropy/interpreter access.
Original programs advance beyond guard initialization; checker acceptance
19 per group still contains unknown thread-registration calls. Trust boot
entropy; no reseed/full entropy-pool/getrandom/production security claim.
No full smoke/filtered delivery/LA user/LTP/score run. Codex implemented,
reviewed, tested and documented; earlier framework involved MiniMax.
```
