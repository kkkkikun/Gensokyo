# 有界 getrandom 与单一启动随机流

2026-11-23，Codex。目标来自原LTP基线及glibc真实278回退；扩展第一批LTP选择以观察实际阻塞，不识别程序名或用常量填随机字节。实现复用既有RFC8439 ChaCha20及trusted boot seed，不引入新密码库。实证见同日阶段记录。

## 来源、所有权与取舍

既有entropy::SOURCE在启动时消费受信任FDT rng-seed，私有key不输出。现在startup AT_RANDOM与syscall共享此单一流；fork只复制用户状态，不复制kernel随机源。每次读取用原Acquire/Release短守卫，失败不重入、不自旋持锁，无state引用跨user entry；用户永远不能写入或读取key。当前没有周期重新播种、外部熵池、运行时reseed、/dev/random或生产级前向/后向状态泄漏恢复声明，counter用完明确失败而不回卷。

选择复用现有流而非每进程生成器，避免fork克隆随机状态；选择固定256B scratch和最多256B完成而非按用户长度分配Vec，保证内核堆/事件时间有界。已初始化且地址有效的<=256B请求完整返回；更大请求短读，调用方可继续请求。GRND_RANDOM与普通模式在ready时同源，不模拟不存在的字节熵额度；这是Linux现代已初始化CRNG的有界接口，不是旧random设备的熵池模型。

原fill仅靠startup16B的对齐避免counter末尾半写。任意syscall长度加入后，对齐假设不再成立，故ChaCha20::fill先检查整个请求的剩余stream容量；exhaustion拒绝保持buffer及counter/cache原状。host反例在最后block剩15B时拒绝startup16，之后仍能取15B，无计数器重用。

## 请求、flags、地址与失败

syscall278借用既有ThreadRequest/完整GPR+FP保存路径，Family恢复kernel root、TLB失效、清活动Space借用后才服务。random_io是可宿主测试的有界copy policy，架构/source storage由Memory/Source窄接口提供；没有新增裸用户指针解引用。

flags按Linux v6.12核对NONBLOCK1、RANDOM2、INSECURE4；未知bit或RANDOM+INSECURE EINVAL，flags按u32宽度。ready时支持有效组合；无seed时NONBLOCK为EAGAIN，普通/GRND_RANDOM请求保存RandomWaiting的整数request/context等待ready。当前seed只在boot装载，故没有seed的普通请求会持续等待，但原Family绝对budget和SIGKILL仍可清理。INSECURE在未ready时明确EOPNOTSUPP：本项目没有低质量fallback，不能假填时钟/地址/固定字节；这项不等同Linux未初始化INSECURE行为。

ready检查先于地址导入，与核对的Linux路径一致；ready时零长度返回0，不访问指针。非零先验证整个逻辑用户窗口/加法，再在实际最多256B内按4KiB边界验证、生成、copyout。首段不可写/内核地址/溢出EFAULT；写过的前缀跨入hole/RO页则返回实际前缀长度，未碰后段。每次生成后的scratch无论copy/source是否成功都用volatile擦除；copyout失败不回退随机流，避免重用可能已观察的输出。key/canary/随机字节不写日志。仅初始化状态与不含字节的结果marker入证据。

Source守卫竞争使用同样NONBLOCK/等待策略；counter耗尽EIO或已写前缀，绝不回卷。单hart/SIE0序列化服务，正常ready小读中不会被另一用户进程夺走Source或改动映射。partial失败与极端counter耗尽边界不能被写成Linux完整信号/熵池兼容。

## 等待与回收

RandomWaiting不保存Memory/Source borrow或slice，只有已进sepc+4的continuation与整数参数；下一循环在kernel root重新检查。不会重执行ecall/加两次PC。kill/timeout沿已有Task::stop/Family::Drop释放VM/FD/signals/thread，禁止重装已杀caller context。完成事件继续受16次syscall quantum限制；等待无ready任务时沿既有绝对deadline检查，不另起timer、不在trap分配。

## 验证、LTP与双架构

- host：RFC向量保持、mixed-size/counter耗尽原子性，flags/zero/large短读/范围溢出/跨页hole前缀/无seed等待和NONBLOCK/Source失败。
- 真实RV：全部flags、<=256完整、large短读、不覆盖canary、RO/PROT_NONE/内核/溢出拒绝，父子输出经pipe比较（不输出字节），128FD占满仍能read。
- no-seed probe：QEMU生成同设备布局DTB后擦除rng-seed payload并重命名属性，传入-dtb；确认kernel实际ready=false而非假设。普通read被SIGKILL；独立root阻塞到Family预算终止后下一程序继续；完整frame/user-PID/heap守恒。默认run参数不变。
- 原getrandom01–05×两libc，以不可改原ELF/库字节和subset环境观察；04的NOFILE setup拒绝保留，不把它算getrandom失败已修或针对case空返setrlimit。

公共policy/ChaCha双架构编译，实际用户调用与等待仅RV。LA用户/PCI/全信号仍缺，NX XFAIL原记录保留，不以构建代替LA用户或官网通过。
