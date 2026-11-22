# 静态 RV ELF 与首个官方基础用例

2026-11-19更新：共享run_bytes已连接initrd与只读ext4磁盘入口。原run.m77lRchC/df30da0b…的六例磁盘日志追回后经Codex独立源比较/原checker复核通过；完整smoke未结束，默认产物仍无正式测试盘入口，详见[首次提交验收](../submission-readiness.md)。下文保留首个write阶段证据，不代表当前只支持单个官方用例。

## 已支持的闭环

内核从固件提供的 initrd 读取有界 ELF，验证后按 PT_LOAD 建立受限用户地址空间，构造启动块、进入 U 态，write/exit 返回内核并回收资源。该路径用官方 pre-2025 源码的 write 用例完成了服务器实跑和原检查器验收；它不是磁盘/execve 路径、整组 basic 或比赛平台得分。

两层实现分工：库内 `elf.rs` 做无副作用的字节解析与策略检查，`user_image.rs` 计算页范围与启动布局；二进制模块 `user_elf.rs` 才操作真实页、栈和切换。arch 保持此前受限用户态入口，syscall 不识别 ELF 名称、Hello 内容或测试标记。

## 构建适配与权限选择

固定官方源对象为 `8b58dd16d26d30f7c74d48d5832d870d3051b703`。原规则在镜像 GCC 上生成 ET_DYN/解释器/动态段（A）；仅加 static/no-pie 后仍有 VA 0 的 LOAD（B）。两者保留且拒绝，不把它们表述为已兼容。最终采用相同源/CRT/库/检查器，附加 `LINK_FLAGS='-static -no-pie -Wl,--build-id=none'` 的适配 C；保持原链接脚本，没有改测试逻辑。C 为 ET_EXEC，entry=0x1000，LOAD 的 offset=VA=0x1000、filesz=memsz=0xf59、RWE；产物 SHA256 `eb510ba1fa2ec7429007d040ee20713953051de2d0adea57ee1124a0280f686b`。

RWE 是显式用户 ELF 策略，不改变内核 text/rodata 权限。底层 PTE 允许普通 user 页的 RWX 编码，但默认用户映射与默认 ELF Limits 仍拒 WX；只有 `Limits::kernel_user_elf()` 与 `UserPagePolicy::AllowWritableExecutable` 选择兼容策略。设备用户映射、越界用户地址和不合法权限仍拒绝。不根据 section 表重新解释运行映射，也不因“没有重定位”就忽略解释器。

## 验证与有界装载

纯解析仅接受 RV ELF64 小端 ET_EXEC；检查文件/程序头范围和数量、checked 算术、filesz/memsz、用户窗口、保留栈、对齐、重叠、段页权限和入口。PT_INTERP/PT_DYNAMIC、ET_DYN 仍不支持。解析器可以描述部分权限一致的共享页布局，但当前装载器进一步显式拒绝任意跨段共享页，不能由解析成功推断一定可以执行。

装载器先确认 initrd 非空、位于 BootInfo RAM 与保留区，长度不超过 1 MiB，才经受控物理视图复制；内核初始化仍负责实际映射与固件停止修改该内存的前提。用户数据含栈总计上限 64 页，内核映射表资源另计。全部解析与资源上限检查后建立空间，逐页清零并复制 filesz 部分，BSS/页尾保持零；按实际段权限发布用户映射，执行前同步指令。空段不占页，已页对齐的结束地址不额外增加页面。失败路径由拥有型句柄释放已取得资源；进入用户态后的退出按 user-mode.md 的 root/TLB/清指针顺序回收。

初始栈一页，SP 16 字节对齐，含 argc=1、通用引导名 init 的 argv[0]、argv NULL 与 envp NULL。布局 helper 返回绝对用户 VA；名称/单字节终止符与四个对齐 word 均在本页。写完后经 copy_from_user 读回指针、字符串和 NULL，失败拒绝进入 U 态。没有完整 auxv、TLS 或通用 Linux 初始栈承诺；实际由用户程序消费 argv 的覆盖仍是后续工作，write 本身不读取它。

FPU 保持关闭。本构建虽标 LP64D，反汇编没有发现浮点指令；它通过不能证明其他硬浮点程序可以运行。压缩指令依赖当前 RV QEMU 的 C 扩展，LA 没有这条用户态装载路径。

## 验收与复现

最终服务器快照 `run.YAr1ptH0`，基于 `7b6965e` 的 dirty 工作区，源码归档 SHA256 `230534ee86cafa99a742cc88a1868967e6664198b1f9b70f9a29ad6108d06043`。固定镜像、8CPU/16GiB、单核、非特权；实际任务为 check → 只构建 adapted → 官方运行/checker → 完整 smoke → 默认 make all。55 项宿主测试和双架构 Clippy 通过；原 QEMU 46 通过、2 LA NX XFAIL保持，RV user 两 profile/nested 单列通过。

官方测试源不入 Git。已有固定官方仓库时，先在本机 WSL 从固定对象提取到忽略目录，再用既有个人服务器配置运行：

```sh
mkdir -p tests-artifacts/official-basic
git -C /path/to/testsuits-for-oskernel archive \
  8b58dd16d26d30f7c74d48d5832d870d3051b703 basic/user \
  | tar -x -C tests-artifacts/official-basic
bash scripts/remote.sh official-run  # check、构建/裁决 A/B/C、官方 C 实跑和聚焦探针
bash scripts/remote.sh final         # 同一快照 check、C 实跑、完整 smoke、恢复默认 ELF
```

串口标记与 Hello 来自用户程序，真实退出 0、物理空闲数 261045→261045；宿主适配器只提取原标记之间的行并调用未修改 `write_test.py`/`test_base.py`，原结果 all=2、passed=2。`OFFICIAL BUILD AND CHECK FLOW COMPLETE` 只表示构建检查流程结束，不能代替 `official-run` 的内核状态/退出/checker验收。

Codex 直接审查源码、原始日志、元数据与原 checker 后接受最小闭环；服务器测试由 MiniMax 执行。原始日志在 `logs/remote/run.YAr1ptH0/`，不入 Git。两次超时、CLI退出4、产物拒绝、栈写入/页边界/argv错误及修复保留在阶段和调试记录。其余30个 basic 用例未运行，尚无 fork/文件系统/动态加载、共享页段支持或平台得分。
