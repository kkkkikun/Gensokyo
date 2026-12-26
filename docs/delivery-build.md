# 过滤隐藏文件后的离线交付构建

## 当前交付构建状态（2026-12-26，Phase 39）

离线交付构建机制（非隐藏 [config/cargo.toml](../config/cargo.toml) + [scripts/prepare-vendor.py](../scripts/prepare-vendor.py) 原始校验和恢复 + 根目录 [Dockerfile](../Dockerfile)）已稳定支撑全部 39 个阶段的持续迭代与官网评测：
- 根目录 `make all` 在无网络固定官方镜像容器中一键生成双架构 release 内核（`kernel-rv`、`kernel-la`，开启 `contest` 特性、`opt-level = 3`、`lto = "fat"`、`codegen-units = 1`）以及纯 Python 离线生成的辅助 FAT32 磁盘镜像（`disk.img`、`disk-la.img`）。
- Phase 39 最终送测版本（`6b426d1` / `74aaec8`）已通过洁净 `make all` 与 24 组双架构只读原盘回归的**逐字节 SHA-256 一致性核验**，并在官网评测 Run 22 中取得 **`2815.1168`**（功能 `2094/2094` 全满分）。

> 以下保留 2026-11-19 至 2026-11-22 隐藏文件过滤修复与首轮独立交付验收的原始历史证据，供溯源对照。

---

最终独立交付运行已验证：run.ab4c57bf的过滤源码/空target离线双ELF、原盘66程序/两组19通过、同默认产物RV/LA无盘启动关机。见[候选阶段](stages/2026-11-22-candidate.md)，不再只用普通工作树运行代替独立产物证明。

2026-11-22最新：线程登记/退出清理已完成。固定pre-20250615原盘（run.33d22ddc）66程序均实际运行，两组各19通过/12失败/1fault；匹配tag原checker接受的19项现unknown0、exit0且资源平衡，不是平台得分。234宿主/双Clippy/用户与线程/进程/恢复/VM回归、源夹具19/32保持；过滤隐藏文件/空缓存离线双ELF构建run.765dfce0通过。LA官方0、LTP未执行；默认协议run.9ed8e4b2也通过（两组/空盘/无盘/双启动）；公开候选文件清单已审阅，尚未暂存或获准提交。见[线程阶段](stages/2026-11-22-thread-exit.md)。

以下较早记录按其阶段快照保留，不代表当前状态。

进程阶段最新：run.020e5149/dirty `f7b47025f4f74f755c3711bac910a5d2e27c5000d6350f055c6c3ab41ac8a5cf` 的18 Python契约、861文件过滤独立源树/空target、disk-suite与默认contest双ELF均通过，task/fetch/overall0。实际ET_EXEC/machine243及258已核，未进行平台提交。对应进程功能和不同快照的真实服务器执行见design/process.md；最后文档修订不需重跑无关内核验证。

后续默认已变为contest，配置文件纳入独立交付树：run.iszGwRoD/511dae58…的18项Python、845文件过滤源树/空target、disk-suite与默认contest双ELF通过；与run.nVMEMi8V默认实际启动同源码归档，见design/boot-plan.md。下文保留最初未接默认入口时的修复证据。

2026-11-19。去年提交要求会过滤隐藏文件/目录。已有非隐藏config/cargo.toml和vendor不足以证明可构建：Cargo要求原始.cargo-checksum.json，还会验证清单里登记的隐藏文件。

## 失败、修复与不变量

首轮run.eppELgFq只恢复校验清单，实际失败于virtio-drivers/.github/workflows/main.yml缺失，make退出101。没有把optional依赖的正常目录构建当作过滤后的证明，也没有删清单条目或改包校验值绕过验证。

11个vendored包已有原清单的非隐藏cargo-checksum.json副本。Codex逐项读取其登记路径与哈希，把22个隐藏输入的原始内容按config/vendor-hidden/<crate>/<SHA256>备份；每份备份与原文件/原清单哈希一致，许可证和包来源仍归第三方，见references.md与备份README。文件主要为VCS记录/CI元数据，不增加依赖或运行其中的工作流。

scripts/prepare-vendor.py在构建前恢复缺失的22项与11份隐藏清单。它验证原始哈希，拒绝路径逃逸/符号链接/冲突现存文件；缺失或损坏备份直接失败。不联网、不生成替代内容、不改原文件、不改原清单/包哈希。逐文件创建，失败可能已恢复先前项，但构建不会继续，也不删除原始证据。

build.sh在Cargo解析前调用，Makefile prepare/fmt/check-virtio和官方程序构建入口也调用，以免过滤后的开发检查先于make all执行时失败。已有完整工作区重复执行返回0项恢复，不改已匹配文件。五项直接契约测试覆盖精确恢复/幂等、损坏备份拒绝、冲突不覆盖、路径逃逸、符号链接不跟随。

## 隔离验收

`bash scripts/remote.sh delivery-check`在原固定镜像、8CPU/16GiB、无网络/非特权运行：

1. 在新日志目录创建独立source树，只复制显式源码/构建/文档/vendor/备份清单；排除所有隐藏路径分量、pycache、原target/logs、tests-artifacts、私有remote.env和原内核二进制。原工作区不删除或覆盖。
2. 断言过滤后没有隐藏路径或私有配置，记录每个输入文件SHA256到source-manifest.json。
3. 使用容器/tmp中新建的空CARGO_TARGET_DIR，运行make all FEATURES=disk-suite，再make all。两架构可选依赖及默认路径都实际编译，不用既有target缓存掩盖缺输入。构建缓存仅是容器临时数据，不作为交付源或日志下载。
4. 检查两份默认ELF的magic/64位/小端/ET_EXEC及机器号RV243、LA258，保留默认和feature产物SHA256与完整日志。没有执行这些ELF，不能从构建通过推导用户态或正式盘支持。

最终run.OgP6kmos，dirty源码归档 `98070c2c5f053d97ac63d30270f9ca150711477161ca6117198db5f78dcc90d1`，任务/证据取回/整体状态均0。16项Python运行器与恢复契约检查通过；独立树过滤后836个文件，实际恢复33项，空缓存的feature/默认双ELF均生成且类型正确。证据在logs/remote/run.OgP6kmos/logs/delivery.BUliqG2K/。前一轮run.IvCgc8hz也有成功构建，但不是上述最终源码快照；首轮否定证据保留。

没有运行完整smoke/LTP、平台提交或LA用户程序；默认产物仍只启动，没有因这次构建验证切换为全盘扫描。此验收证明当前可选功能/默认构建在模拟过滤条件下可重建，未证明Git中已包含所有需要的未跟踪文件。正式提交前仍须按获准具体范围核对文件集，不能git add .或把dirty归档冒充已提交版本。

## AI与提交草案

Codex独立定位/实现/服务器验证/撰写记录，用户此前已授权不依赖MiniMax。22份原始内容来自此前锁定的第三方包；不归本项目原创。未暂存、commit、push或平台提交。

```text
build: restore exact vendor inputs after hidden-file filtering

Back up original registered hidden crate metadata by content hash and
restore it before Cargo resolves dependencies. Preserve original package
and file checksums; reject corruption, conflicts and symlink/path escapes.
Add source-only delivery checks with a fresh target directory.

Validation: 16 Python contract tests; run.OgP6kmos filtered-source offline
suite/default builds for RV/LA and ELF headers. Preserve the initial missing
.github checksum-input failure. No kernel runtime/full smoke/LTP/platform
validation in this stage. Codex implemented, tested and documented;
third-party metadata retains its original provenance and licenses.
```
