# 2026-11-25 LA 原 pselect 小批与边界探针

承接[原生 pselect6 阶段](2026-11-25-pipe-pselect.md)，对原 LA 发布盘（`pre-20250615`，ref `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`，`sdcard-la.img.xz` SHA256 `3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）中的 `pselect01`、`pselect02`、`pselect03`（含 `musl`/`glibc` 及 `_64` 变体符号、用例表与只读段反汇编）核对源码依赖并挑定固定小批 `"pipe-pselect": ["pselect01", "pselect02", "pselect03"]`。三者分别覆盖基于 `tst_timer_test.c` 的 7 档超时采样（`1000..1000000 us`）、关闭描述符 `EBADF`/`nfds=-1` `EINVAL`/负秒 `timespec` `EINVAL`，以及忽略 `>= nfds` 位的常规文件调用 `pselect(fd, &readfds, NULL, NULL, &{0,0}, NULL)`；均不依赖命名 FIFO（`mkfifo`）或块/loop 设备，仅与已实现的 72 号 `pselect6`、常规文件、匿名管道就绪与定时等待路径相关。`musl` 侧 `_64` 与基础二进制逐字节一致，`glibc` 侧 `.text`/`.test`/`tcases` 布局一致而文件头/符号长相差 8–16 B；本批维持 3×2 共 6 个原 ELF，每项预算设为 25 s，原参数与计时阈值均不修改。

## 固定基线与定向补充

- **配置入口**：在 [ltp-profiles.json](../../tests/regression/ltp-profiles.json) 新增 `"pipe-pselect"`（预算 25 s，清单 SHA256 `77cc5f722a9f3343f211badaf48505fbd56007fd49a1aec47474a47745cfa6e9`），并在 [remote.sh](../../scripts/remote.sh) 新增 `ltp-la-pipe-pselect`。
- **原盘基线 `run.4rhUkKtL`**：任务、取回均 0，源码归档 SHA256 `0940691af8d87a4c6e50600ccc88243185f1bda39b6c523dd421d2a245810962`，串口 `logs/remote/run.4rhUkKtL/logs/ltp-probe.xgJWV8LA/serial.log` SHA256 `fbbe338b2459e538fca4c8e27c99b2db85f3e268edb2cb91c6efbadc90fc4a22`，子集盘前后 SHA256 均 `74733ab3c63fb3de071a79d18347464ba65318a4286b84c3db1d64240bab3d3b`。未改动内核代码下，`pselect01`/`02`/`03`（`musl`＋`glibc`）**全部 `exited=0`**，共 `22 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`、0 超时，帧与命名空间堆平衡。
- **定向正反例加强**：未发现需改内核的共同缺口；在双架构用户集成探针 [proc-stat.c](../../tests/user/proc-stat.c) 补充与原测例对应的边界正反例：闭合高 FD 位在 `nfds = high` 时被忽略并清零结果（返回 `0` 而非 `EBADF`）、`nfds = 128` 扫描捕获闭合位（`-9` 不拷贝输出）、负秒 `{ -1, 0 }` 与超界纳秒 `{ 0, 1000000000 }` 返回 `-22`、`mmap(..., PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS)` 只读页在 `nfds = 0` 被忽略（返回 `0`）而在可读就绪写入前以 `-14` 原子拒绝且保留其他已就绪集不半写。内核 Rust/ASM 代码零改动。

## 最终串行验收（同一快照、固定容器）

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`（8CPU/16GiB、断网、nightly2025-05-20、QEMU 10.0.2、guest 1GiB/smp1）。四轮最终串行运行的 dirty 源码归档 SHA256 均为 **`f892b1a0ece1e8d1843982ace11420ba0eed03b8eb5d91e40b5bd9d71f20a48d`**，恢复出的默认产物也逐字节一致：
- 默认 `kernel-rv` SHA256：`4828139491b1bef78c0c289cfc6aa42803152fcf7eb32220c5a1e3f3613647a5`
- 默认 `kernel-la` SHA256：`cdec0ef47a4c2f49a28b055058e28bf6897b6e8c5fe7e6085ecd1497420fe983`

### 1. 双架构定向与代码门禁：`run.CHYQo0p4`（`proc-stat-check`）
- 任务、取回均 0；包含 `cargo fmt --all --check`、298 项宿主单元测试全通过、4 组 Clippy `-D warnings`、RV64/LA64 [proc-stat-probe.sh](../../scripts/proc-stat-probe.sh)（均 `exited=0`、`children=20 reaped=21`、`unsupported syscalls count=0`、`frames` 与 `namespace` 堆平衡）、`wait-rusage`/`exec`/`abi` 探针与默认双构建。
- 串口日志：`logs/remote/run.CHYQo0p4/logs/proc-stat.bBKD3MHF/{riscv64,loongarch64}/serial.log`、`wait-rusage.AK1YOftQ/`、`exec-probe.lzYXwNAL/`、`abi-probe.iYpRv1Fc/`。

### 2. 新 LA 原小批：`run.6AejzH6F`（`ltp-la-pipe-pselect run.RDUEbjw6`，每项 25 s）
- 任务、取回均 0；`Restored vendor inputs: 0`；实际 LA 探针内核 SHA256 `3ee03176436cc1113a9443b4f8768cebc50530b509d10d66da31890e6803ee19`；子集盘前后 SHA256 `ca9a3e027741ac7f0d6584b0f1ff9993f7e2663e9124395299ad4266730fb42f`；串口 `logs/remote/run.6AejzH6F/logs/ltp-probe.L4WVp2Oa/serial.log` SHA256 `b18ddd014ed71e4e8e19e6807a30cef9b71707ca610da47df012f95fee98fa51`，`integrity_problems = []`。

| 原 ELF | 输入 ELF SHA256 | 退出 | TPASS | TFAIL/TBROK/TCONF | 未支持系统调用（次数/序列） | 进程与资源回收 | 唤醒次数 |
|---|---|---:|---:|---:|---|---|---:|
| `/musl/ltp/testcases/bin/pselect01` | `d236a559...622641` | `0` | `7` | `0/0/0` | `1: [167]` | `children=1 reaped=2`, balanced | `1608` |
| `/musl/ltp/testcases/bin/pselect02` | `f8843964...202461f` | `0` | `3` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `97` |
| `/musl/ltp/testcases/bin/pselect03` | `b0d83153...7f5c42` | `0` | `1` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `89` |
| `/glibc/ltp/testcases/bin/pselect01` | `debc1c36...247af5` | `0` | `7` | `0/0/0` | `3: [435, 167, 179]` | `children=1 reaped=2`, balanced | `1611` |
| `/glibc/ltp/testcases/bin/pselect02` | `0e7af183...72a26b8` | `0` | `3` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `104` |
| `/glibc/ltp/testcases/bin/pselect03` | `d923ae7e...353a529` | `0` | `1` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `96` |

- 合计：`22 TPASS`、`0 TFAIL`、`0 TBROK`、`0 TCONF`、0 超时；`167=prctl`（`tst_timer_test.c` 回退 50 us）、`435=clone3`、`179=sysinfo` 为 glibc/LTP 既定可选辅助调用。

### 3. 原 select 小批回归：`run.7rZfkbCF`（`ltp-la-pipe-select run.RDUEbjw6`，每项 25 s）
- 任务、取回均 0；实际 LA 探针内核 SHA256 `3ee03176436cc1113a9443b4f8768cebc50530b509d10d66da31890e6803ee19`；串口 `logs/remote/run.7rZfkbCF/logs/ltp-probe.YdtDtw0p/serial.log` SHA256 `10dbe71d09136c4b8a0e167ec7f4b42f94b6f2b1d40e64f6b0c4f612a2153a07`；子集盘前后 `5f93346d9329134e2568f4ed801989cdc8e9d9f4ec4731d5fcc138c89d112fb9`；`integrity_problems = []`。
- 六项全部 `exited=0`，无超时，帧与堆均平衡：
  - `musl/select02`：`14 TPASS`、`3 TCONF`、`unsup=5:[167×5]`、`children=5 reaped=6`；`glibc/select02`：`14 TPASS`、`3 TCONF`、`unsup=12:[435,167,179...]`、`children=5 reaped=6`。
  - `musl/select03` 与 `glibc/select03`：各 `16 TPASS`、`24 TCONF`、`unsup=0`、`children=45 reaped=46`。
  - `musl/select04` 与 `glibc/select04`：各 `4 TPASS`、`3 TCONF`、`unsup=0`、`children=5 reaped=6`。
  - 合计：`68 TPASS`、`0 TFAIL`、`0 TBROK`、`60 TCONF`、`72` 未支持调用归零。

### 4. 原 poll/ppoll 小批回归：`run.N1KzvtVe`（`ltp-la-pipe-poll run.RDUEbjw6`，每项 15 s）
- 任务、取回均 0；实际 LA 探针内核 SHA256 `1948e373c55f9aac4528e584cb0c02014ddf4e2752c37d85890936d386a013ec`；串口 `logs/remote/run.N1KzvtVe/logs/ltp-probe.rYzbXyDX/serial.log` SHA256 `0c1bffa9b72648186c9af36e07ea6dbed554706a331f59b793a34099302838a6`；子集盘前后 `f17e95a26f5297d266a265a3ac0bedeeead37279de1527dec686b2767f6aeb37`；`integrity_problems = []`。
- 六项全部 `exited=0`，无超时，帧与堆均平衡：
  - `musl/poll01` 与 `glibc/poll01`：各 `2 TPASS`、`unsup=0`、`children=1 reaped=2`。
  - `musl/poll02`：`7 TPASS`、`unsup=1:[167]`；`glibc/poll02`：`7 TPASS`、`unsup=3:[435,167,179]`，`children=1 reaped=2`。
  - `musl/ppoll01` 与 `glibc/ppoll01`：各 `20 TPASS`、`unsup=0`、`children=8 reaped=9`。
  - 合计：`58 TPASS`、`0 TFAIL`、`0 TBROK`、`0 TCONF`。

## 已知限制与不跨边界声明

- 本阶段小批结果仅作为当前工作树在服务器容器受限子集环境下的验证证据，`ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`，不代表完整 LTP 通过、官方 LA `basic` 全量或平台得分。
- 原盘 `select01`（命名 FIFO）、两套 `wait403` tainted 缺口及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 两组历史缺口继续保留，本轮未跑全量 LTP 或平台裁定。

## Conventional Commits 草案

```text
test(ltp): validate original LA pselect01-03 cases and add boundary probes

Add the bounded `pipe-pselect` manifest profile (pselect01/02/03, 25s budget)
and server runner target, inspect the pre-20250615 LA release binaries, and
confirm all six musl/glibc ELFs exit 0 with 22 TPASS and balanced resources
without kernel modifications (0 unsupported calls in pselect02/03; optional
167/435/179 retained in pselect01). Extend `tests/user/proc-stat.c` with
dual-arch probes for ignoring closed descriptors at/above `nfds`, full
128-descriptor EBADF scanning, negative/overflow timeout EINVAL, and atomic
EFAULT when copying out to a read-only fd_set page.

Verified serially on the final snapshot (`f892b1a0`):
- proc-stat-check (`run.CHYQo0p4`): fmt, 298 host tests, 4x clippy, RV/LA probes
- ltp-la-pipe-pselect (`run.6AejzH6F`): 6 ELFs exit 0, 22 TPASS
- ltp-la-pipe-select (`run.7rZfkbCF`): 6 ELFs exit 0, 68 TPASS, 60 legacy TCONF
- ltp-la-pipe-poll (`run.N1KzvtVe`): 6 ELFs exit 0, 58 TPASS
Baseline `run.4rhUkKtL` (0940691a) is preserved. Full LTP and platform were not run.

AI assisted binary inspection, harness addition, boundary probes, serial server
verification, and documentation.
```
