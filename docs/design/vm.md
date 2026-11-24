# 页粒度VM记录、私有映射与事务页表

本文件保留最初 private VM 阶段设计与证据。2026-11-23 的 [共享 VM](shared-vm.md) 扩展了原边界：UserFrame 区分 private/shared，fork 对 shared 保留同页，整页 shared EOF 不分配物理页。下文“仅 private/拒绝 shared/所有页复制”是历史阶段范围，不能再作为当前全部行为。


2026-11-20。真实GNU解释器在分配初始TLS时需要匿名mmap，不能通过返回未映射地址或绕开解释器继续。本阶段把地址空间从固定ELF/brk推进到可变私有映射；仍不是完整Linux VM、共享内存、COW或按需分页。

## 所有权与选择

`mm/user_vm.rs`是`mm/user.rs`的私有子模块，复用现有FramePool/IdentityRam与页表算法。每个用户页记录拥有的frame、VA、期望权限及文件整页EOF标记。ELF/栈/普通映射与heap仍分列表，但验证、保护、fork和解除映射共享同一页所有权规则。PROT_NONE和整页EOF无有效硬件leaf，仍有真实拥有型记录和初始化frame，故地址不会被hint/非固定映射误用；恢复权限保留字节。

采用完整私有页表候选而非原地多leaf修改：复制当前kernel U0和用户leaf到新OwnedTableStore，完成全部操作后交换root/store，随后回收旧树/旧用户frame。数据页不因复制页表被共享给另一进程；旧数据由原记录持有到commit。任意数据/元数据/页表分配或文件读取失败，candidate析构，原root、字节和映射不变；metadata Vec容量可能保留到Space Drop，是有界容量而非遗失frame。与逐leaf日志相比，它增加临时表页与复制成本，换取当前规模下清晰的失败边界；没有宣称性能最优。

所有立即回收VM API是unsafe：调用方必须在唯一hart、SIE0、kernel root活动且已失效该用户空间旧TLB、无活动Space借用/外部页引用时调用。生产入口新增拥有型MemoryRequest，经trap正常退栈/释放借用后在进程族处理；没有在异常内分配或跳过Rust析构。六参数mmap使UserEvent最大尺寸门从320增到352字节，仍inline/无trap分配，终止UserEnd不膨胀。新root由下一切片重新安装；可执行映射/权限变化后fence.i，kernel W^X/U0叶不变。

## 行为和边界

- mmap默认从0x30000000找真实空洞，hint可用则采用，否则fallback；排除所有拥有页（含无硬件leaf的保留）和kernel映射，非固定分配避开整个未来brk保留区。零页仍不映射。固定替换只能影响用户页；NOREPLACE对已保留页返回EEXIST，kernel窗口不能替换。
- 私有匿名映射初始化为零，单次最多16MiB、每Space VM事务提交后最多8192个拥有页；这些是明确资源策略，分配不足返回ENOMEM。当前急切分配，包括PROT_NONE，不提供swap/懒分配/COW，也不声称Linux overcommit或压力能力。
- 文件映射仅真实可读普通文件的MAP_PRIVATE：按显式offset读真实后端，不改变FD共享偏移，私有写不回写磁盘，关闭fd后映射仍由Space拥有。部分末页余字节零，整页超出EOF无leaf且标记为文件EOF；未启用信号处理，子页故障的wait状态按SIGBUS编码，PROT_NONE优先为SIGSEGV。不把MAP_SHARED偷偷改成private，明确EOPNOTSUPP。
- mprotect覆盖所有拥有页，包括ELF/解释器/栈/heap，遇洞整段拒绝，改回权限仍保留内容。Sv39的write-only请求实际包含read；PROT_NONE不通过无R/W/X的非法leaf伪装。匿名RX真实执行与写保护须硬件实跑。
- munmap按页舍入长度、允许空洞，只移除拥有页，不能删kernel leaf；部分区间不影响邻页。零页空范围可无操作解除，但不能建立映射；brk被保护/固定替换后的heap记录仍与所有权同步，收缩可回收无访问页。
- fork急切复制所有页的字节/权限/EOF状态（包括无leaf页），父子frame分开；heap无需强制旧RW假设。元数据不把共享映射、并发修改文件或懒缺页描述成已支持。

当前页记录是页粒度的VMA表示，非区间树；查空洞/验证和完整页表复制有扫描成本，上限和宿主/来宾预算保留，未做性能承诺。后续若扩共享/COW/可写文件/大工作集，需要更丰富backing句柄、区域索引和并发/回收协议，不能沿用“全部唯一frame”的假设。

faccessat48同时接真实lookup和root启动凭据语义：存在性来自真实Node，readonly挂载拒绝W_OK，普通文件X_OK仍须执行位；未实现一般凭据切换/DAC/ACL或新flags接口，不是无条件返回0。

## 现有证据与待验收

设计参考直接读取Linux v6.12的mm/mmap.c、mm/mprotect.c（仅接口/flags/范围/错误语义，原件与SHA存于references.md）。没有复制实现、引入区间树依赖或将本实现称为Linux同实现；高阶flags/共享/过量承诺等边界按实际支持记录。

run.80854287（dirty源码归档 `56e0cff2e127b83859924e1a3729906574d8c7506edad472fd64764c1ab67ab3`）vm-core通过make check/227宿主、默认双和contest Clippy、原user三轮12场景/2定向/nested及默认双构建。新增内核VM probe实际断言无访问页fork/字节隔离、权限、固定替换中data预算/表预算/读取失败回滚、旧root/内容不变、kernel UART隔离、heap保护/收缩及最终frame全回收。配额注入不是全机真实OOM；旧fork probe同时保持。

run.01fe3129真实用户VM probe也已通过：硬件PROT_NONE/只读/解除映射故障、8子进程wait状态、hole/refused-protect/fixed/NOREPLACE、真实文件私有字节/尾零/关闭FD/EOF SIGBUS、保留区hint、写指令后转RX并真实返回7、资源恢复。自写probe不计官方新增通过。随后补零页空范围语义并扩大相关回归，最终结果待追加；原盘TLS是否前进必须实跑，不能由这两个probe代替。

LA仅共有算法/构建，当前生产Memory事件仍RV。没有新FPU状态、线程/TLS注册、共享futex、完整文件权限/写、mremap/懒paging/实际LTP或平台分数声明。Codex直接设计、实现、审查、验证和文档；前置框架涉及MiniMax，开发者掌握程度未验证。未暂存/commit/push或恢复原AgentHub。

## 最终相关检查与原盘

先单独验收VM的run.4bda80a9/dirty归档 `0d78411a8afe061d3fea3589e26bc4b835c39631d3c0449b66dd48e3dc86b3dc` 完整vm-check通过所有定向门，到源夹具19通过/12失败/1fault时按已有失败返回1、fetch0；包括新增零页空范围检查。随后原盘run.e0b027f1/`e663a7988618d7e31316feb7ae8896fb009d8d6181ece4b3e54a1372cfae1421`越过TLS分配但66项load fault，未完成；实证不能将mmap实现直接等同原盘可运行。

直接反汇编/库源码定位遗漏AT_RANDOM，接[启动随机输入](startup-random.md)后最终run.2d9acdb9/dirty归档 `4a6a5c227138b589b97645b128e9e4c62b1196dec4896f1f1fe5d49ed413c9d6`：230宿主、双默认/contest Clippy、user/nested、VM、真实解释器链/auxv、进程/预算、64槽恢复、metadata/FD及默认双构建保持。完整源夹具仍19/32，全32已跑，task1为功能余缺、fetch0。新数据/表配额与BackingIo错误探针原root/字节/frame不变；不是宿主真实OOM测试。

同一最终RV kernel SHA `d83a77aada0c18a4c042b521c1d95ebf720c9139bc1ad92c6dc67fca85411357` 用于原盘run.4cc0636b/归档 `29dc4445e8053241928546169a0ba20b0fb0e73d3c0743732776d3f6a46535dd`。66项实际进入原程序，含辅助共50 exit0、14失败退出、2fault，66资源记录平衡，原盘raw95973543…不变。匹配发布tag commit4b40ee92…原checker每组19/32接受，但启动unknown96/99仍在，工程状态为19 unsupported而非完整支持/平台得分，详见../platform-image-audit.md。此观察是推进，不是目标完成。

完整原件在run.2d9acdb9的vm-probe.To0ymUD5/elf-chain.Xk91UAwT等及raw run的platform-probe.5eyX04fc；独立复核摘要commander-audit.json关联两个输入和判定源码。所有代码为7b6965e基线上的dirty快照，原始日志/二进制不入Git，未把不同archive当同一版本。未重复无关全smoke/过滤交付，已知LA NX XFAIL保留，LA用户/LTP/平台仍未验。

提交草案仅文字：

```text
feat(mm): transact private user mappings on owned page tables

Track desired protection and file-EOF reservations with uniquely owned
frames. Build candidate page trees before fixed-map/unmap/protect commits;
preserve old roots/data on allocation or backing-read failure. Integrate
heap and eager fork ownership, no-access restoration, EOF wait signals and
instruction fences. Dispatch six-argument memory events after kernel-root
restoration; keep kernel/device leaves protected and reject fake shared maps.

Validation: VM kernel failure/ownership probes, real user anonymous/file
private mappings, protection faults, fixed/hole/fork isolation, EOF signals
and RX execution; full related regression in the 230-host final snapshot,
source basic19/32 with known failures retained. Original programs now run
after the separate AT_RANDOM fix, but unknown96/99 and other failures remain.
No shared/COW/lazy VM, LA user, LTP or score claim; full smoke/filtered
delivery not repeated. Codex implemented/reviewed/tested/wrote docs;
earlier framework involved MiniMax. No staging or submission authorized.
```
