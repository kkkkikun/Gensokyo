# 2026-11-24 LA64 原始 basic 基线与解释器路径

用户授权固定学校服务器验收及后续轮次。FCC 原生 C 与相关保护回归已在 `run.3MtyghHn` 运行并取回，`run.hfFyntK6` 双架构 contest-boot 完成。直接从 Windows UNC 调用 PowerShell runner 受 RemoteSigned 签名限制，项目原有 WSL runner `bash scripts/remote.sh` 可自动执行。详见[FCC 阶段](2026-11-24-la64-fcc.md)。

## 原盘与复现

固定发布 `pre-20250615` 的 `sdcard-la.img.xz`（资产 264111425，293268140 字节，压缩 SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）。原盘 raw 4294967296 字节，SHA256 `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`。每次在学校固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58` 独立构建和解压，8 CPU/16 GiB、离线非特权、QEMU 10.0.2、nightly-2025-05-20，guest 1 GiB/smp1/VirtIO PCI/readonly。完整命令、版本、串口和输入摘要见各 run。未修改原始盘、ELF 或发行库。

- `bash scripts/remote.sh la-platform-probe`。本地与服务器都完成压缩 SHA 校验，随后在固定容器内解析和原盘启动。
- `bash scripts/remote.sh la-platform-probe run.RDUEbjw6`。按摘要核对同一压缩资产后以硬链接复用，只省传输，仍独立构建及执行。原压缩件只读，路径限定为项目内合法 run ID，拒绝资产 symlink。
- 运行记录包含两个 test_echo 辅助程序。正式基本项每组32。离线执行 `python3 -B scripts/adjudicate-platform-basic.py <summary.json> tests-artifacts/platform-source-pre-20250615`，checker 固定 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`。用 `git diff --ignore-cr-at-eol` 核对 checker 路径内容，当前 CRLF 检出没有内容差异。

## 失败归因与最小修正

| 服务器 run | dirty 源码归档 SHA256 | 观察（任务、取回均为0） |
| --- | --- | --- |
| `run.RDUEbjw6` | `280ab3384e9be6a3184f2f9fbf9b22bc7ac50691d6638f734341e80d05ce7f16` | `logs/platform-probe.ZarPv2qf`，66 次因为 `interpreter path lookup failed` 拒绝，未进入用户态。`adjudication-f10f836a` 两组各32项未运行 |
| `run.BAw4SDAS` | `c514a9a3c701e1eeda186ec4952461318331551db805f13663c8555692fcf71d` | `logs/platform-probe.saM0A5xP`，同66路径全部越过查找，拒于 `interpreter size outside bound`，仍未进入用户态。`adjudication-f9070131` 两组各32项未运行 |

两轮 QEMU 正常关机，原盘运行前后 SHA 相同，12 个抽查 ELF 的 SHA 逐项相同，帧与 namespace 堆全平衡，`integrity_problems=[]`。这证明运行记录完整。两次 checker 退出1保留未运行状态。两轮均无 basic 通过结论或官网计分。LA 基线内核 SHA `80b20b06bd011e884a585fe60716a393bf62b88b619a1b846d9dd51021425d4c`，加入绑定后 `dff09003b517a445f5cae0b2f6de15009cacec38c4e8e556f6cf176744326c16`，后者同批 RV 产物 `e4a46fce04f1052f116e28c77f8e8cb26a24bda853dd6ec31a4918a46c0e91c4`。

盘根无 `/lib64`。两组各六个样本都是 LA LP64D 动态 ELF，每对样本 SHA 相同，PT_INTERP 指向 `/lib64/ld-linux-loongarch-lp64d.so.1`。只读 `debugfs` 核对 `/glibc/lib` 中含原 loader。将 `/lib64` 加为 LA 启动配置的可选别名，沿用只读 namespace 的节点、权限和生命周期，RV 继续载入原配置。分组依盘上目录，未凭目录名把抽查样本认作两种不同的 libc。详见[设计](../design/la64-release-basic.md)。

复查 loader 原字节，1,385,368 B，SHA `5201d1507ebcdaebc2ec2e728c68ba2fdca503b9e1e7a95cc177ce576ebdc2bb`，读证在 `logs/remote/run.RDUEbjw6/asset-inventory.log` 和 `ld-linux-loongarch-lp64d.so.1.readelf.log`。现有 `read_interpreter` 在读入前拒绝超过1 MiB。两个 PT_LOAD 的合计文件字节仅165,608，第二段偏移 `0x26f40`，文件末端的大量字节无需映射。下一阶段优先设计有界读取 ELF 头、程序头和 PT_LOAD 的装载器，保留文件长度/溢出检查与独立页预算；同时审查启动和 `execve` 共享路径、只读快照及失败回收。保留 2 MiB 内核堆现状，没有用提高整文件上限代替验证。

## 回归与交付

`run.1YsBHygC` `contest-check`（源码归档 `606ac10c73103d91b35b99827d6bfd9bcc998722d346e262493ea8d74314c038`）任务和取回均0。291宿主、双架构默认及 contest Clippy、RV 静态两组各6项和 LA 静态两组各7项、空盘/无盘通过。LA 夹具无 `/glibc/lib`，覆盖可选绑定源不存在仍能正常运行。交付清单显式包含 `config/boot-plan-la.conf`。同归档的 `delivery-check` `run.iMa4GAFq` 任务和取回均0，29项 Python 全过，用1139份过滤后的文件和全新目标缓存离线构建双架构 disk-suite 与 contest，默认产物检查均通过。交付隔离树的产物摘要另见 `logs/delivery.kVaLV0NY/default-kernels.sha256`，不与原盘运行产物混用。

本轮未重新执行 RV 原盘、全 LTP、LA 动态执行或网站评测。保留历史 RV 30/32×2、LA NX XFAIL及此前失败证据。Codex 完成复审、原盘入口、只读绑定、服务器验证与文档。未暂存、提交或推送。
