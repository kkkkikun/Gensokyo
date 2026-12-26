# WSL 不可启动命令时的服务器临时通道（2026-11-19–20 历史记录）

> [!NOTE]
> **历史辅助脚本记录**：本文档记录 2026-11-19–20 期间本机 WSL 服务短时异常时启用的临时原生 PowerShell SSH 运输脚本设计（含临时私钥 ACL 保护与清理机制）。该脚本仅作开发期可选辅助，**不是**内核构建或评测依赖；正式离线构建入口统一为根目录 [Makefile](../Makefile) 与 [Dockerfile](../Dockerfile)。

11/20新增固定platform-probe数据运输：已核对官方pre-20250615 RV压缩盘id264113517/284247048字节和发布SHA2b59aee4…，仅该公开数据独立上传并服务端验摘要；整个平台资产目录（含partial）不进源码包。原raw只在新server runtime保留、readonly=on，不反复回传4GiB副本。固定镜像/资源/隔离及凭据租约不变，未增加privileged/host根挂载或恢复原AgentHub。实际66拒绝而非通过，见platform-image-audit.md。

2026-11-19。WSL状态查询成功但两次启动Linux命令返回Wsl/Service/0x8007274c；UNC文件仍可读。没有据超时重启发行版、终止用户其他进程或变更全局环境。用户已明确授权Codex独立实现/构建/服务器验证，AgentHub原uncertain目标仍暂停，本通道不操作其控制数据。

scripts/remote-native.ps1仅复用项目原remote.env、原WSL SSH配置/已信任known_hosts及其中配置的身份；SSH原生客户端到同学校服务器，不新增主机授权。所有主机/端口/用户名在运行时解析，不写入公开代码或控制台。StrictHostKeyChecking=yes、禁止更新hostkeys/agent转发/额外forward与复用控制连接；仅固定任务白名单、原摘要镜像、8CPU16GiB/pids512、非特权/无网络Docker，保留原缓存和每次新源快照。

Windows不能直接使用UNC私钥的ACL。本阶段确实创建了**临时私钥副本**：先在用户本机临时目录建立仅当前SID拥有、禁止继承的ACL并核对，再写原身份字节；原私钥及其权限未改。仅供该次SSH/SCP使用，不传入容器、不进入源码归档或日志。内存字节清除，finally仅删除本次明确新建的少数文件和空租约目录，不递归清理其他数据。每次任务报告租约移除，最终只读盘点残留目录为0；不把操作系统强杀时finally也必然运行作为保证。

UNC脚本受本机签名策略阻止，执行的是本代理自编写脚本的本地临时代码副本，并核对哈希后运行、用后删除；没有修改执行策略或加载第三方脚本。公开脚本可被审阅，个人连接诊断只在忽略的logs内，源码归档清单检查排除logs、.git、remote.env、内核二进制及镜像。凭据副本在源目录外。

服务器验证上传归档SHA后才解包、执行固定driver，记录task.status，结果tar仅含普通文件并校验允许路径。任务非零也回收完整证据，task/fetch/overall分列；连接/取回不确定不能新任务替代，保留原run目录先检查。--RecoverRun只读取原归档hash/driver/task.status并重取原结果，校验原任务文本，不执行driver。

原format快照run.6a53197b已经执行，首版Windows ProviderPath混入原生tar/.NET路径导致本地提取/元数据写入失败。修复为Resolve-Path.ProviderPath后用同run恢复，核对task0/fetch0，没有重新派发format；原错误日志保留。后续run.e6ff1a98、run.4a09a18c等以原资源约束完成真实QEMU验证并清理租约。失败和机密诊断不入Git。

这是可选开发运输工具，不是提交所需Windows依赖；Linux构建入口仍make all/scripts/build.sh。临时通道没有改变内核测试标准、授权Git提交或平台上传。Codex独立实现并验证，提交草案：

```text
build: add a scoped native SSH fallback for server checks

Reuse existing project authorization and strict host verification when WSL
process startup fails. Protect and clean per-invocation identity leases;
preserve snapshots, separate task/fetch results, and recover the original
job without replay. Keep credentials out of source/log output and Docker.

Validation: original format recovery plus server context/core/user/nested
checks; normal/error lease cleanup and zero residual lease directories.
No global WSL/SSH policy changes, AgentHub recovery or platform submission.
Codex implemented and documented.
```
