# 有界用户 brk

## 语义与资源

raw SYS_BRK=214，状态在UserAddressSpace内：请求0查询当前break；成功返回新break，拒绝/可回滚分配失败返回旧break且不改变旧内容。官方测试库的brk直接return syscall，不能把其注释或普通libc包装的0/-1语义混入raw ABI。

堆从最高PT_LOAD内存结尾的页对齐地址开始，与镜像分开；上限为起点+1MiB与用户栈页下界的较小者，最多256页。初始化层自身检查范围/容量且拒绝重复set_heap，不能靠覆盖旧heap释放仍有映射的帧。用户堆页U=1 RW/NX；它不是内核固定2MiB arena。

break按字节变化，映射按整页变化，页内缩小保留该页；只对新分配页承诺零初始化，不承诺同页缩小后重新扩展的字节自动清零。增长记录本次页，失败移除本次新映射、保留旧break和内容。表页记账先try_reserve，heap页/retired列表初始化时有界预留；用户参数不能让已承诺容量的列表任意增长。

## 生命周期与错误

解除映射只把数据帧移至retired，调用方执行实际arch flush后，才通过unsafe release_retired释放。成功缩小和失败增长回滚都遵守此顺序。HeapChange区分Changed/RolledBack/Unchanged/Refused，内部错误也按可能有PTE变动处理；不能在Err分支直接返回而跳过失效/释放。

移除前核对PTE实际物理页与拥有句柄一致，unmap返回错误不能被忽略，更不能随后释放仍映射的帧。仍映射的页保留拥有权；任意内部损坏后的完整恢复不是当前保证。无用户可触发的越界请求可以绕过检查变成panic；正常单核、关中断、独占地址空间借用保持。空中间页表仍保留至整个空间销毁，不把数据页回收等同于表页立即全回收。

## 证据与限制

首版官方brk 3/3和普通探针通过，但Codex审查发现回滚漏flush/retired释放、忽略unmap、重复初始化及分配边界缺口，因此拒绝据此接受整个内存阶段。修订轮监督器900.8秒超时且已停止，没有业务成功报告；但Codex随后直接读取源码与已经取回的run.F1khXSxA/run.PAXuK2en：两者状态0、同dirty归档`a18db233173de19af077455113a8d484244b2fcb7faa18b44181432679ed6bb2`，基于7b6965e。是否有后续源码差异仍在下一执行任务起始核对，不伪造监督器成功。

日志支持76项宿主/双架构Clippy、write/getpid/uname/brk原checker分别2/2、3/3、2/2、3/3，标准46通过/2LA NX XFAIL，新RV user两profile（三轮十场景=30次及两定向项）、nested通过。新页零、跨页写读、缩小后实际页故障、非法请求保持旧状态均有探针。

测试预算只在user-probe特性下控制帧分配，制造“部分增长成功后再失败”，不是实际耗尽整机RAM；探针检查重复失败/旧内容/回滚页不映射、retired不积累、重复set_heap拒绝，另注入unmap错误确认仍映射帧未释放。源码明确实际sfence位于unsafe释放之前；不把这些有界探针扩大为任意故障/SMP都已验证。

当前只接受本有限资源/单任务范围，LA没有用户brk实跑。后续mmap、fork、动态页表生命周期与时钟仍需独立验证。原始失败和SHA抄写纠正见basic-continuation与debug-log；服务器执行由MiniMax完成，设计/复审由Codex定稿，未提交。
