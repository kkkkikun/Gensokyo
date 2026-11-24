# 每任务 NOFILE 与有界 FD 分配

2026-11-23，Codex。目标是解除原getrandom04的真实setrlimit setup失败，并兑现可观察的描述符上限，而非只让setrlimit返回0。最新证据见同日阶段记录。

## 状态所有权与选择理由

Task持有一个Copy的resource::NoFile（soft/hard两个u64），初始各128，独立于Files和VM。fork复制值；子改限不影响父，同凭据调用方可prlimit读写同一Family的其他用户任务；zombie仍持该元数据直到reap，避免Files在stop已Drop后丢失limit。未来exec应保留同一Task资源，不把它误重置为新root默认值。当前没有CLONE_THREAD多线程组；并未实现其共享signal/rlimit模型。

不把限额同时存入Task与FD表，避免双写和zombie兜底状态。Family在每次File服务/重试时取当前soft快照，传入Table::_limited分配接口；Table只持描述符，lookup/read/write/close/fork和CLOEXEC清理不按soft裁掉已有FD。旧不带limit的便利方法只供trusted bootstrap和host用；生产File分配路径已逐项检查为limited。限制变更无堆分配/新unsafe，16B每Task使64槽额外消耗约1KiB，保持2MiB堆与既有峰值门，不为未实现的全部资源预置可变数组。

## 软/硬与权限边界

NOFILE约束新分配FD的数值范围[0,soft)，不是当前打开数。已有100号FD可在soft3甚至hard降为0后继续存在；低位有洞时可分配，即便高FD使总打开数超过soft。降低上限不关闭FD。固定物理槽位/系统上界MAX_FDS128不改，独立OpenFiles全族256描述符上限仍ENFILE，不能用soft截断替代真实配额。

所有用户进程目前是同一不可变root凭据，具有本项目有界的resource-management权限，可降低hard后重新提高至物理上限128；soft>hard EINVAL，hard>128（含INFINITY）EPERM，验证失败不改任何字段。此上界类似固定nr_open，非Linux全capability/userns实现，尚无非root凭据变化/其他UID权限模型。Kernel supervisor没有用户资源对象，显式EOPNOTSUPP；缺失/负pid ESRCH。zombie有资源对象，可查询/修改，reap后ESRCH。

## ABI与错误顺序

支持prlimit64 261，以及RV64 getrlimit163/setrlimit164（两个u64、16B；pid/resource参数按相应int宽度）。新值先从调用者copyin，目标PID随后解析，读出old快照，验证/提交，再copyout old；指针不转Rust引用。old/new可重叠。getrlimit的NULL输出/setrlimit的NULL输入EFAULT；prlimit两个NULL是合法无输出查询。

根据Linux v6.12 sys.c实查，成功更新后old_ptr copyout EFAULT保留新限制，不能声称所有错误都事务回滚；copyin/资源值验证错误则不变。其他资源保持原固定查询/等值写回，变化仍明确拒绝，并非完整rlimit执行。errno优先顺序与NOFILE之外的全部Linux细节不作超出实测的兼容声明。

## 分配、事务与回收

open/dup/F_DUPFD/dup3/pipe2均用soft边界。open在create/truncate前检查低位槽和pool容量，路径存储准备仍先于后端变更；单hart/SIE0无调度/重入契约保持。pipe预检两个低位槽，只有一个洞时EMFILE且不写用户pair/不发布半个FD。库内二次发布失败关闭首个owner，原RAII清理仍在。

普通dup无可用FD为EMFILE；fcntl minimum>=soft为EINVAL，先校验旧FD（坏旧FD EBADF），arg按f_dupfd的unsigned int收窄；dup3目标>=soft EBADF且不替换已有目标。源FD可高于soft，目标必须在范围内。fork遍历完整表，包括已超soft的合法FD，按原规则共享offset/status、FD-local flags独立；NoFile是单独复制的任务元数据。

FileWaiting的读写通过已有FD完成，不因soft变化被关闭或失效；请求重试仍拿最新limit快照。所有更新/分配服务在kernel root、原user borrow已结束、唯一hart/SIE0，16B逻辑更新不需要额外锁；不声称SMP安全。增加资源字段不改变UserContext/FP布局或事件上界。

## 验证与双架构

host验证数字边界/高FD存活、pair不半发布、目标拒绝不覆盖、dup/fcntl零上限错误区分、验证回滚及Hard恢复/Copy隔离。真实RV验证raw163/164与261、alias/坏输入/坏输出提交顺序、无创建/截断副作用、零限额getrandom、父子/阻塞peer更新和zombie生命周期。相关ABI/953896B ELF36子、FD/pipe/job与回收回归，再先两项原getrandom04、相关random十项、core六项、最后原basic盘。

公共NoFile/FD算法双架构编译；运行链仅RV。无LA用户/PCI、全信号、全资源限制或官网评分结论，既有NX XFAIL保留。
