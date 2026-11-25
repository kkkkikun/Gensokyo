# 2026-11-25 LA 原 `futex-core` 小批：`MAP_SHARED | MAP_ANONYMOUS` 与共享匿名 `futex`

承接 [pipe-sig 阶段](2026-11-25-pipe-sig.md)，对官方 `pre-20250615` LA 盘（`3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b`）其余 `futex_*` 二进制逐项反汇编并核查依赖后，排除依赖 `pthread_create` 的 `futex_wait03`/`futex_wake02` 及并发拉起 `55` 子进程提前触达固定 `2 MiB` 堆上限的 `futex_wake03`，固定 `"futex-core": ["futex_wait01", "futex_wait02", "futex_wait_bitset01", "futex_wake01"]`（每项预算 `15 s`）。

## 基线诊断与中间调试留痕

- **配置入口**：在 [ltp-profiles.json](../../tests/regression/ltp-profiles.json) 新增 `"futex-core"`（`15 s` 预算，清单 SHA256 `feb2b4e1f141ba657477050fb11da92deaadf2ebd0d95b5ae9fda8f5ad833b58`），在 [remote.sh](../../scripts/remote.sh) 新增 `ltp-la-futex-core`。
- **原 ELF 基线 `run.mTLs7jTV`**（归档 SHA256 `b015dff10acf358ce9e723b98d15dbdc027009e67d516b181b0118dcc08482ea`，串口 [serial.log](../../logs/remote/run.mTLs7jTV/logs/ltp-probe.1Sbo63Hk/serial.log) SHA256 `d72d7c38cc30ac40fd4665207414dadebba048df93423a106feccd3a174ac180`，LA 探针内核 `0574447e80dbecac704122a03a9b746a3ba995438416bb6957ed82d2fab289ab`，子集盘前后 `8022ecb8701cfb7ec3ec7242ae2ebe7d355605f0af192a66df06e88707449228`，默认恢复 `kernel-rv` `01284d67e5e4dc211a4ac99dd8392055529a56022e523e86176126439c3497b2`、`kernel-la` `bd16402718c8a9a91aed950bb31e48ecba115f8502918f7864e276f3559629a3`，`Restored vendor inputs: 0`，`integrity_problems = []`，合计 `24 TPASS / 0 TFAIL / 2 TBROK / 0 TCONF`）：
  - `musl/futex_wait01` 与 `glibc/futex_wait01`：均 `exited=0`，各 `4 TPASS`（唤醒 `98` / `105`，`children=1 reaped=2`）。
  - `musl/futex_wait_bitset01` 与 `glibc/futex_wait_bitset01`：均 `exited=0`，各 `2 TPASS`（唤醒 `92` / `99`，`children=1 reaped=2`）。
  - `musl/futex_wake01` 与 `glibc/futex_wake01`：均 `exited=0`，各 `6 TPASS`（唤醒 `106` / `113`，`children=1 reaped=2`）。
  - `musl/futex_wait02` 与 `glibc/futex_wait02`：均 `Exited(2)`，各自停在 `futex_wait02.c` `TBROK: mmap(..., PROT_READ | PROT_WRITE(3), 33 /* MAP_SHARED|MAP_ANONYMOUS */, -1, 0) failed: EOPNOTSUPP (95)`（唤醒 `84` / `91`，`children=1 reaped=2`，全部 8 项 `unsupported = 0` 且资源平衡）。
- **中间失败快照（保留于 `logs/remote/`）**：
  1. `run.dsihui2j`（`Status: 2`，归档 `545f49be56e561c89fcd3ab9fe1549d724725448b7c70ef73873711f20cdab98`）：`cargo +nightly-2025-05-20 fmt --all --check` 报告 [user_vm.rs](../../kernel/src/mm/user_vm.rs) 新增宿主单测一行 `assert_eq!`（当时第 620 行）折行差异，已按 `rustfmt` 对齐。
  2. `run.neTiXJPD`（`Status: 2`，归档 `aca2210c33e990ff297e936c14a32b998d9b0f35a8076d1ba3c6cf8040ee3579`）：`cargo +nightly-2025-05-20 test --lib` 在 [user_vm.rs](../../kernel/src/mm/user_vm.rs) `mod tests`（第 511 行）报告 `E0432: unresolved import crate::mm::FramePool`（`FramePool` 已通过父模块 `use super::*` 可见），移除重复导入路径后编译通过。

## 最终串行验收（同一冻结快照、固定容器）

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`（离线、`nightly-2025-05-20`、QEMU 10.0.2、guest 1GiB/smp1）。**全部八轮串行运行**共享同一源码归档 SHA256 **`6b51e92aaf60d2e666518396c14082aaba993da27f59ffd87ae3b315c2ce6df5`**（`Restored vendor inputs: 0`），恢复出的默认产物逐字节一致：
- 默认 `kernel-rv` SHA256：`afef86deb8a61ff2fa69772a98efd41bd9b1565d49adea03949e9ead7070904b`
- 默认 `kernel-la` SHA256：`90cbd52c2bb0ebeb04aa41de5ef8263c102d2eb97187abe0d756ad238d1402c9`
- 远端服务器运行时目录与磁盘：`round_runtime_left=0`、`total_runtime_left=0`（服务器 `560G used`、`432G avail`、`57%`）。

### 1. 双架构定向与 VM 探针门禁：`run.zyMULZlj` 与 `run.Igl2uQgF`
- **`run.zyMULZlj`（`proc-stat-check`，Status 0）**：覆盖 `cargo +nightly-2025-05-20 fmt --all --check`、`304 passed; 0 failed` 宿主单元测试（新增 [user_vm.rs](../../kernel/src/mm/user_vm.rs) 两项 `shared_anonymous_*` 单测）、4 组 Clippy `-D warnings`、RV64/LA64 [proc-stat-probe.sh](../../scripts/proc-stat-probe.sh)（均 `exited=0`、`SHARED ANON MMAP FORK MPROTECT AND FUTEX OK`、`children=29 reaped=30`、`unsupported syscalls count=0`、`frames` 与 `namespace-lifetime` 堆平衡）、RV64/LA64 `wait-rusage`（`children=4 reaped=5`）、`exec`（`children=1 reaped=2`）、`abi`（`children=7 reaped=8` 与 `children=36 reaped=37`）与默认双构建。
  - 串口日志：`logs/remote/run.zyMULZlj/logs/proc-stat.zWuMwmqz/{riscv64,loongarch64}/serial.log`（`2d09e69b...` / `d7f08953...`）、`wait-rusage.yRq7UYuI/{riscv64,loongarch64}/serial.log`、`exec-probe.iS50KNJ7/serial.log`、`abi-probe.hDcf8pLj/serial.log`。
- **`run.Igl2uQgF`（`vm-probe`，Status 0）**：验证更新后的 [vm.c](../../tests/user/vm.c)（`0x23 MAP_SHARED_VALIDATE|MAP_ANONYMOUS == -95` 与 `0x21` 分配/零读/释放往返）全部通过，[serial.log](../../logs/remote/run.Igl2uQgF/logs/vm-probe.FAsUQUac/serial.log)（`bfbe6e00...`）输出 `exited=0`、`children=8 reaped=9`、`unsupported=0`、`frames=260912->260912 live=0`、`heap` 平衡。

### 2. 新 LA 原 `futex-core` 小批：`run.EAjVZvdU`（`ltp-la-futex-core run.RDUEbjw6`，每项 15 s）
- 任务、取回均 0；LA 探针内核 SHA256 `09f27ab4c469fd9c0f3c1a7f73c97bfb1bfb0079cc6f92e74ebccfbeea299a34`；子集盘前后 `98133da26a73c9428851198ff4d6cb1bf87ccff3631c112e5244b8a4538aeb77`；串口 [serial.log](../../logs/remote/run.EAjVZvdU/logs/ltp-probe.bafzk1IG/serial.log) SHA256 `b1b263100183b5f8c91ce68f76232de4b6c62323ce2d9af03e88b1728d2836c7`，`integrity_problems = []`。

| 原 ELF | 输入 ELF SHA256 | 退出 | TPASS | TFAIL/TBROK/TCONF | 未支持系统调用 | 进程与资源回收 | 唤醒次数 |
|---|---|---:|---:|---:|---|---|---:|
| `/musl/ltp/testcases/bin/futex_wait01` | `a6c48dcf...7c028a15` | `0` | `4` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `98` |
| `/musl/ltp/testcases/bin/futex_wait02` | `03b2a1e7...72ecc0f` | `0` | `1` | `0/0/0` | `0` | `children=2 reaped=3`, balanced | `112` |
| `/musl/ltp/testcases/bin/futex_wait_bitset01` | `26755610...c10975b` | `0` | `2` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `92` |
| `/musl/ltp/testcases/bin/futex_wake01` | `07cabb3e...8b0cab` | `0` | `6` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `106` |
| `/glibc/ltp/testcases/bin/futex_wait01` | `dc6816b6...c4ffb486` | `0` | `4` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `105` |
| `/glibc/ltp/testcases/bin/futex_wait02` | `5594dc0a...2871258` | `0` | `1` | `0/0/0` | `0` | `children=2 reaped=3`, balanced | `109` |
| `/glibc/ltp/testcases/bin/futex_wait_bitset01` | `1cdfac7d...cc7330` | `0` | `2` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `99` |
| `/glibc/ltp/testcases/bin/futex_wake01` | `ef72343a...fbfd0b6` | `0` | `6` | `0/0/0` | `0` | `children=1 reaped=2`, balanced | `113` |

- **对比基线与合计**：`musl/futex_wait02` 与 `glibc/futex_wait02` 由基线 `Exited(2)` `TBROK (EOPNOTSUPP 95)` 均转正为 `exited=0`、`TPASS: futex_wait() woken up`；全批 8 项合计 **`26 TPASS`、`0 TFAIL`、`0 TBROK`、`0 TCONF`、0 超时、`unsupported = 0`**，且全部 8 项资源平衡（`frames=260872->260872 live=0`、`heap` 与 `namespace-lifetime` 守恒）。

### 3. 既有 LA 小批回归（同冻结快照 `6b51e92a`，均零超时、资源平衡、`integrity_problems = []`）
- **`run.9dXBLxEx`（`ltp-la-pipe-sig`，15 s）**：LA 探针内核 `09f27ab4c469fd9c0f3c1a7f73c97bfb1bfb0079cc6f92e74ebccfbeea299a34`；子集盘前后 `acb10243f1b1f0077ad693b422b256094324c3294eea1f337262fbb578d32358`；串口 [serial.log](../../logs/remote/run.9dXBLxEx/logs/ltp-probe.ZDNTeJY6/serial.log) SHA256 `45ddcce18c2a9b49918953f9eb372286be9538eb9c9b4e19042590fbd45e1abc`。`pipe02`/`pipe08`/`pipe11` ×2 六项全 `exited=0`，`musl`/`glibc` `pipe13` 各自通过 `2`/`10`/`27` 子进程三轮后在 `100` 子进程迭代因既有 `2 MiB` 固定堆 `vm-metadata=1` 返回 `-ENOMEM` (`Exited(2)`)；共 **`150 TPASS`、`0 TFAIL`、`2 TBROK`、`0 TCONF`**、全部 8 项 `unsupported = 0`（唤醒 `105/90/1040/1947/106/97/627/1061`，子进程/回收 `2/3, 1/2, 71/72, 86/87, 2/3, 1/2, 71/72, 70/71`）。
- **`run.yMNith6M`（`ltp-la-pipe-io`，15 s）**：LA 探针内核 `09f27ab4...`；子集盘前后 `f1efb426f690311bebd21401e6cbf3bde907ba54ca33328e1abd20d7b7cc2713`；串口 [serial.log](../../logs/remote/run.yMNith6M/logs/ltp-probe.nT9IARuT/serial.log) SHA256 `8a4c28af8fd5e74ad70e3fd5d62343a49fc698c2852b60d2742c9fb3c5dc823d`。`pipe03`/`09`/`12` ×2 六项全 `exited=0`，共 **`18 TPASS`、`0 TFAIL`/`TBROK`/`TCONF`**、`unsupported = 0`（唤醒 `90/163/118/97/166/121`）。
- **`run.cRwQYVY4`（`ltp-la-pipe-poll`，15 s）**：LA 探针内核 `09f27ab4...`；子集盘前后 `df2285b1de5806ca95400d5c294d027b1d92e398cbfe6d297ea5bc5faf17470a`；串口 [serial.log](../../logs/remote/run.cRwQYVY4/logs/ltp-probe.YR34ucJM/serial.log) SHA256 `488708851001ed8a56238c6a13a59264322af46df68d7c092801420dc5dc9de9`。`poll01`/`02`、`ppoll01` ×2 六项全 `exited=0`，共 **`58 TPASS`**（保留 `poll02` `unsup=1:[167]` 与 `3:[435,179]`，唤醒 `94/1611/290/101/1614/255`）。
- **`run.lhe0AzdC`（`ltp-la-pipe-select`，25 s）**：LA 探针内核 `bf9db925ed5627a62b54f808253b239f262d11d74d5f16d9c7eeb65db2d81314`；子集盘前后 `e7c640620abd27d35c4a16e261cdaad63cacae0b5bb2de4f51bbd574a3d5d829`；串口 [serial.log](../../logs/remote/run.lhe0AzdC/logs/ltp-probe.GXXCw57n/serial.log) SHA256 `36a871a8718fde8c5b68cd40af8a8624f86c5090eb4732fcf1471353f6926430`。`select02`/`03`/`04` ×2 六项全 `exited=0`，共 **`68 TPASS`、`60 TCONF`、`0 TFAIL`/`TBROK`**（保留 `select02` `unsup=5:[167,167]` 与 `12:[435,167]`，唤醒 `3351/748/5340/3314/491/5323`）。
- **`run.ud9L1H5s`（`ltp-la-pipe-pselect`，25 s）**：LA 探针内核 `bf9db925...`；子集盘前后 `607305b23cdbafc0ebbf3976f7c26f0d3327eb935a6a2cfe3d5ae215234dc3ec`；串口 [serial.log](../../logs/remote/run.ud9L1H5s/logs/ltp-probe.YdIaX0TP/serial.log) SHA256 `4f689f4bb7e70bbec121eed10452ea4555966d5b9f23271f3fdb6c25b69af9f8`。`pselect01`/`02`/`03` ×2 六项全 `exited=0`，共 **`22 TPASS`**（保留 `pselect01` `unsup=1:[167]` 与 `3:[435,179]`，唤醒 `1608/97/89/1611/104/96`）。

## 已知限制与不跨边界声明

- 全部结果仅作为受限子集服务器验证证据，`ltp_verdict = "not_adjudicated"`、`platform_score_confirmed = false`，不构成全量 LTP 或平台计分依据；本地暂存区为空，未执行 `git add`、`git commit`、`git push` 或平台提交。
- 保留 `futex_wait03`/`futex_wake02`（`pthread_create`）与 `futex_wake03`（`55` 子进程触达既有 `2 MiB` 堆上限）、`pipe13` 100 并发子进程堆上限、`select01`（`mkfifo`）、两套 `wait403` 的 tainted 缺口以及原盘单 ext4 缺 `/dev/vda2` 的 `mount`/`umount` 缺口。

## Conventional Commits 草案

```text
feat(mm,syscall): support MAP_SHARED|MAP_ANONYMOUS shared pages across fork

Add `MemoryBacking::SharedAnonymous` and `UserFrame::SharedAnon(Rc<OwnedFrames>)`
in `kernel/src/mm/user.rs` and `user_vm.rs` so shared anonymous mappings allocate
zeroed physical frames from `FramePool` (keeping the fixed 2 MiB kernel heap for
only the small `Rc` control block), share the exact physical pages across
`fork_copy_inner` for both regular VM pages and heap pages, roll back cleanly on
allocation failure, retain contents across `PROT_NONE`/`mprotect`/`msync`, and
reclaim each pool frame on the last `munmap` or space drop.

Enable `MAP_SHARED | MAP_ANONYMOUS` in `kernel/src/file.rs::memory_inner` while
preserving `-EOPNOTSUPP (-95)` for unsupported sharing modes such as
`MAP_SHARED_VALIDATE`, allowing cross-process shared `futex(98)` keys
(`Key::Shared(mapping.physical)`) to match across `fork()` on anonymous shared
pages.

Add host VM unit tests (`mm::user::vm::tests::shared_anonymous_*`), update
`tests/user/vm.c` unsupported validate / roundtrip assertions, extend
`tests/user/proc-stat.c` & `scripts/proc-stat-probe.sh` (`children=29 reaped=30`)
for dual-arch shared-anon fork/mprotect/msync/futex checks, and register the
bounded `futex-core` profile (`15s`).

Verified serially on frozen source archive `6b51e92a`:
- `proc-stat-check` (`run.zyMULZlj`): fmt, 304 host tests, 4x clippy, RV/LA probes
- `vm-probe` (`run.Igl2uQgF`): updated vm.c exited 0, children=8 reaped=9
- `ltp-la-futex-core` (`run.EAjVZvdU`): futex_wait01/02, futex_wait_bitset01,
  futex_wake01 x2 all exited 0, 26 TPASS, unsupported=0, balanced=true
- `ltp-la-pipe-sig` (`run.9dXBLxEx`): 150 TPASS, 2 TBROK (pipe13 100-child ENOMEM)
- `ltp-la-pipe-io` (`run.yMNith6M`): 18 TPASS
- `ltp-la-pipe-poll` (`run.cRwQYVY4`): 58 TPASS
- `ltp-la-pipe-select` (`run.lhe0AzdC`): 68 TPASS, 60 TCONF
- `ltp-la-pipe-pselect` (`run.ud9L1H5s`): 22 TPASS
Baseline `run.mTLs7jTV` and intermediate failures preserved; remote
runtime_left=0; no full LTP or platform run was executed.

AI assisted disassembly inspection, implementation, host/user probes,
serial verification, and documentation.
```
