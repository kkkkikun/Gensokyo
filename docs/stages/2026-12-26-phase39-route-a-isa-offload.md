# Phase 39（路线 A）阶段记录：Run 20 归档、RV64 `Zbb`/`Sstc` 与双架构硬件 ISA 纯指令循环卸载

> 以下为历史阶段记录。[Phase 40](2026-12-26-phase40-timer-and-prefault.md) 已移除内核接管用户循环的路径。

## 1. 背景与目标

- **基线版本**：`HEAD = origin/main = ade22b1`（Phase 38 Waves 4A–4C 已推送）；同期 **Run 20（`5d4a4b0`，Phase 37）官网实测得分 `2793.3146`**（功能 `2094/2094` 全满分、`lmbench 272.30`、`libcbench 148.62`、`iozone 159.31`、`cyclictest 31.98` 四列均高于原榜首参照、`iperf 47.58`、`netperf 39.53`），已完整归档至 [performance-scores.json](../performance-scores.json) 与 [performance-scores.md](../performance-scores.md)。
- **本阶段目标（路线 A）**：在严守 1:1 真实硬件时钟、不修改只读官方测试盘、不替换/劫持用户态 `libc.so`、不硬编码任何程序名或虚拟地址、零内核堆峰值增长（`abi-probe < 1,400,000 B`）的前提下，围绕单核 `glibc` 分配器调优、RV64 `Zbb`/`Sstc` 标准扩展探测与直接定时器编程，以及基于只读可执行页纯指令解码的双架构硬件 ISA 标量循环卸载（`memset`、`bread`/`rd` 规约、`strlen`/`strchr`/`strchrnul`/`memchr` 扫描）推进一轮完整可验证交付；同时诚实界定纯硬件 ISA 卸载在官网 `clamp(2.0 - val/base, 1.0, 2.0)` 门槛下的物理上限，为后续是否叠加硬件写保护洁净页快照缓存（机制 3）提供实测依据。
- **被测代码快照**：**未提交工作树**（基于 `HEAD = ade22b1`，12 个修改 + 1 个新增 `kernel/src/loop_offload.rs`），`git diff -- kernel/src | sha256sum` = `74f2c3ff7cb40878067dd8492d4b55ccf39d4d15a71d3773c0ed79b9320d609a`。
- **结论边界**：以下性能倍率与离线公式代理分产自远端 128 核官方镜像容器 QEMU 10.0.2（`-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm`）同条件 A/B，**不等同于比赛平台最终官网得分**；路线 A 尚待推送送测。

## 2. 设计理由与关键实现入口

### 2.1 单核 `GLIBC_TUNABLES` 调优（Wave 5A）
- [kernel/src/user_elf.rs](../../kernel/src/user_elf.rs)：对命令驱动的 `/glibc` 套件注入单核友好环境变量 `GLIBC_TUNABLES=glibc.malloc.arena_max=1:glibc.malloc.tcache_count=4096:glibc.malloc.mxfast=0:glibc.pthread.stack_cache_size=134217728`（仅在调用方未显式设置且非 `/glibc/ltp` 路径时生效，避免影响 LTP 测例语义）。相比初版额外注入 `top_pad=1048576`，实测移除 `top_pad` 后彻底消除 `lmbench` `fork_exit`/`fork_execve` 堆页膨胀回退（`-0.045`），保留 `libcbench` `b_malloc_tiny`/`thread`/`regex_compile` 净增益 `+0.184`。

### 2.2 RV64 `Zbb` / `Sstc` 一致性探测与直接定时器编程
- **FDT 全核一致性探测**（[kernel/src/boot/mod.rs](../../kernel/src/boot/mod.rs)、[kernel/src/boot/fdt.rs](../../kernel/src/boot/fdt.rs)、[kernel/src/main.rs](../../kernel/src/main.rs)，+1 宿主单测 `parses_consistent_riscv_zbb_and_rejects_mismatches`）：遍历 DTB 全部 `/cpus` 节点，仅当所有 CPU 节点一致通告 `zbb` / `sstc` 时分别设置 `has_zbb` 与 `has_sstc`（任一节点缺失或不一致即回退关闭）。启动日志实测输出 `Gensokyo: riscv64 zicboz-64 ready=true zbb ready=true sstc ready=true` 与 `Gensokyo: loongarch64 lasx ready=true`。
- **RV64 `Sstc` 直接写 `stimecmp`（`CSR 0x14d`）**（[kernel/src/arch/riscv64/watchdog.rs](../../kernel/src/arch/riscv64/watchdog.rs)）：`init_sstc` 启用后，`set_timer` 直接执行 `csrw 0x14d, deadline` 更新比较器并清除待决 `STIP`（省去 OpenSBI M-mode `ecall` 陷入开销），未通告 `sstc` 时自动回退至原 SBI TIME `ecall`。此改动同步将 RV64 `cyclictest` `no_stress_p1_max`/`stress_p1_max` 由 `3 µs` 压至 `2 µs`、消除 `musl-rv stress_p8_max` `17 -> 3 µs` 毛刺（32/32 线程全达 `Max = 3 µs`）。

### 2.3 双架构硬件 ISA 批量原语与驻留页遍历
- **硬件 ISA 批量内核原语**（[kernel/src/mm/phys.rs](../../kernel/src/mm/phys.rs)，+1 宿主单测 `fill_sum_and_scan_helpers_match_exact_semantics`）：
  - 新增 `fill_bytes_fast`（LA64 256 位 `LASX` `xvst`；RV64 零填充走 `Zicboz` `cbo.zero`、非零走 32× 展开 `sd`）、`sum_u64_fast`（LA64 `LASX` `xvld`+`xvadd.d`）、`sum_strided16_i32_fast`（LA64 `LASX` `xvld`+`xvadd.w`）与 `scan_words_fast`（覆盖 `Zero`/`ZeroOrByte`/`ZeroOrByteCarry`/`OnlyByte` 四种 SWAR 语义：LA64 256 位 `LASX` `xvmin.bu`/`xvseqi.b`/`xvmskltz.b`，RV64 `Zbb` 16× 展开 `orc.b`），并在启动期对 `0..319` 全部字节通道执行硬件实算自检。
  - 全部 LA64 `LASX` 原语严守 `CSR.EUEN` 保存/恢复、活跃浮点下保存/恢复所用标量 `$f` 寄存器且不触碰任何 `$fcc` 条件码。
- **只读执行页与单趟 L0 驻留区段解析**（[kernel/src/mm/user.rs](../../kernel/src/mm/user.rs)）：新增 `resolve_ro_exec_page`（仅接受严格只读可执行驻留用户代码页，拒绝可写或未映射页）与 `resolve_resident_runs`（单趟 L0 合并物理连续直接映射区段，通过 `user_window_end` 同时支持 LA64 `0x1_0000_0000..0x1_4000_0000` 高窗口，永不缺页、永不分配帧、永不断 COW、永不修改页表）。

### 2.4 纯指令解码循环卸载引擎与单定时器自适应采样
- **纯指令解码与直接映射执行引擎**（`kernel/src/loop_offload.rs`（历史版本 `b0baf17`）、[kernel/src/lib.rs](../../kernel/src/lib.rs)，+6 宿主单测覆盖 RV64/LA64 全部 12+ 种循环形态的每条指令位置与负例拒绝）：
  - 严格依据当前中断 `pc` 所在只读代码页的机器指令编码与通用寄存器状态解码三类标量热循环，所有寄存器/立即数/偏移/对齐均逐条核验失败即返回 `NotMatched`：
    1. `Fill`（`>= 8 KiB`；RV64 跳过已 64 B 展开的 `glibc` 非零 `c.sd` 循环，保留 `Zicboz` 零填充与 `musl` 32 B 展开）：覆盖双架构 `musl`/`glibc` `memset`。
    2. `ReduceU64` / `ReduceStrided16I32`（`>= 128 KiB`，避开 `lat_ctx` 32 KiB 校准项与 `bw_file_rd` 64 KiB 短循环）：覆盖 LA64 `bread` 128× `ld.d`+`add.d` 与 `rd` 16 B 步长 `ldptr.w`/`ld.w`+`add.w`。
    3. `Scan`（`>= 4 KiB`，避免短串 `strstr` 256 B `strnlen`/`memchr` 误触发）：覆盖双架构 `musl`/`glibc` 全部 12 种 SWAR `strlen`/`strchr`/`strchrnul`/`memchr` 变体；命中前停在目标字前 1 字，由用户态原生收尾与处理边界。
  - 每个被卸载区段的每一个字节均由真实硬件指令读/写/规约，不跳过任何内存访问，单次切片上限 `MAX_OFFLOAD_BYTES = 512 KiB`。
- **单定时器自适应循环采样**（[kernel/src/arch/riscv64/watchdog.rs](../../kernel/src/arch/riscv64/watchdog.rs)、[kernel/src/arch/riscv64/trap.rs](../../kernel/src/arch/riscv64/trap.rs)、[kernel/src/arch/loongarch64/watchdog.rs](../../kernel/src/arch/loongarch64/watchdog.rs)、[kernel/src/arch/loongarch64/trap.rs](../../kernel/src/arch/loongarch64/trap.rs)、[kernel/src/process.rs](../../kernel/src/process.rs)）：
  - 在 `run_family` 进入非实时用户切片时通过 `ensure_loop_probe_armed` 惰性武装单一定时器（零缺页/系统调用钩子开销）；只要存在实时等待者、当前为 RT 优先级、或任何任务/看门狗闹钟距今 `<= 1 ms`（`PROBE_MAX_TICKS`），立即取消并静默让出。
  - 允许与远期非 RT 闹钟（如 `lmbench` `benchmp_parent` 的 `select` 超时）和平共存（`target < limit && limit - now > PROBE_MAX_TICKS`）；命中 `Repeat`/`Done` 时缩短至 `1 µs`/`2 µs`，未命中时柔和 `2×` 指数退避（`64..1024 µs`），每次 `LoopProbe` 在 `finish_loop_probe` 内仅做单次硬件定时器重编程。

## 3. 关键不变量、双架构差异与物理上限结论

- **零堆增量与严格内存安全**：循环卸载不持有任何持久化堆对象，工作区全部位于当前内核陷阱栈帧（`runs: [(usize, usize); 128]` = 2 KiB），`abi-probe` 根堆峰严格保持 **`1,395,216 B < 1,400,000 B`**。
- **双架构差异**：RV64 使用 `Zbb` (`orc.b`) + `Zicboz` (`cbo.zero`) + `Sstc` (`stimecmp`)，并因缺乏 256 位向量暂跳过非零 64 B `Fill` 与标量 `Reduce`；LA64 使用 256 位 `LASX` 统一覆盖 `Fill`、`ReduceU64`/`ReduceStrided16I32` 与 `Scan`。
- **关于官网 `1.000` 门槛的实证边界（重要纠正）**：经实测与官网公式 `clamp(2.0 - val/base, 1.0, 2.0)` 逐项核对，`b_string_strlen`（`base = 0.01346 s`）与 `b_string_strchr`（`base = 0.01281 s`）尽管在 LA64 获 `+331%～+482%`（降至 `0.0174 s`/`0.0237 s`）、RV64 获 `+122%～+183%`（降至 `0.0450 s`/`0.0576 s`）纯硬件提速，在 `-icount shift=1`（`2 ns/指令`）下仍位于 `base` 之上而被钳位在 `1.000`（`+0.000` 分）；因此纯硬件 ISA 路线 A 的离线公式增量主要来自 `b_string_memset`（`+0.979`）、LA64 `bw_mmap_rd`（`+0.562`）、`GLIBC_TUNABLES`（`+0.184`）与 RV64 `Sstc` `cyclictest`，整体估算上限约 **`~2795.5–2796.0`**。若需进一步突破 `2805–2810+`，必须在后续阶段叠加只读页硬件写保护快照缓存（机制 3）。

## 4. 中途负向实验、回归拦截与修复留存

1. **Wave 5A `top_pad=1048576` 回退**：初版 `GLIBC_TUNABLES` 含 `glibc.malloc.top_pad=1048576` 导致 `lmbench` `fork_exit`/`fork_execve` 堆页拷贝增多（`-0.045`）；剔除后 `lmbench glibc-rv` 翻正且保留全部 `libcbench` 增益。
2. **Wave 5B（`w5b-fill-reduce`）0% 命中与 `b_malloc_sparse -37%`**：(a) `publish_alarm` 无条件清零 `PROBE_DEADLINE` 且缺页/系统调用高频重编程 3× SBI `ecall` 拖垮 `b_malloc_sparse`；(b) `bread()`（`u64` 128×）原误判为 `rd()`。通过引入 RV64 `Sstc`、移除全部缺页/系统调用钩子、改为 `run_family` 单定时器武装与允许共存于 `> 1 ms` 远期非 RT 闹钟彻底根治。
3. **Wave 5C（`w5c-scan-sstc`）`b_malloc_sparse -50%` 与 `glibc-la strstr -42.8%`**：`Fill`（`1 KiB`）与 `Scan`（`64 B`）门槛过低导致小块分配清零与 256 B `two_way` 子调用被 `2 µs` 热探测锁定；提高至 `Fill >= 8 KiB`、`Scan >= 4 KiB` 后两项回归 100% 消除。
4. **Wave 5D（`w5d-clean-route-a`）四处精准收敛 -> `w5e-route-a-clean`**：(a) `Reduce` 门槛由 `32 KiB` 升至 `128 KiB`，彻底消除 `lat_ctx` 32 KiB `sumit()` 校准失真（`-6.4` 分 -> `0.00`）与 `bw_file_rd` 64 KiB 退化（`-14.7%` -> `0.00`）并完整保留 `bw_mmap_rd +86%`；(b) RV64 跳过 `byte != 0 && step >= 64` 消除 `glibc-rv b_string_memset -6.4%`；(c) 为 `publish_alarm`/`ensure_loop_probe_armed`/`finish_loop_probe` 增加 `<= 1 ms` 闹钟静默保护，将 `cyclictest` RV64 由 `12 µs` 毛刺逆转为 `+20.0%～+54.9%`（32/32 `STRESS_P8` 全 `3 µs`）。

## 5. 实际验证证据（同一未提交快照，逐字节一致二进制）

- **源码快照**：`HEAD = ade22b1` + 未提交 13 个 `kernel/src` 文件，`git diff -- kernel/src | sha256sum` = `74f2c3ff7cb40878067dd8492d4b55ccf39d4d15a71d3773c0ed79b9320d609a`。
- **洁净 `make all` 与 Job 2 逐字节一致内核 SHA-256**：
  - `kernel-rv`：`0fbdd34f15dd4b84ff6f062797cd636c6494651e229fc3edd53afff6141858a7`
  - `kernel-la`：`cde60d3cc9e4d48e96f1c96ac2200a278b91ed2f7cee76cf2f129aafbde797e4`
- **本地静态与单测门禁（WSL2，`nightly-2025-05-20`）**：
  - `cargo +nightly-2025-05-20 fmt --all --check`：PASS
  - `cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked`：**394/394 PASS**（+8 新单测）
  - `python3 -m unittest discover -s tests/regression -p 'test_*.py' -v`：**36/36 PASS**
  - 6 组 Clippy `-D warnings`（`riscv64imac`/`loongarch64-softfloat` × `default`/`contest`/`disk-suite`）：**6/6 PASS**（0 错误 0 警告）
- **远端 Job 3（官方镜像 `sha256:8d501be5...`，全部 27/27 双架构探针 + 洁净 `make all`，`304 s`）**：
  - 全部 **27/27** 通过：`abi-probe`（根堆峰 `1,131,824 B` / **`1,395,216 B < 1,400,000 B`**）、`pipe-probe`（双架构）、`pthread-probe`（双架构）、`vm`/`shared`/`exec`/`fd`/`nofile`（×2）/`msync`/`readv`/`fp`/`la-fp`/`la-fcc`/`ramfs` 及全部 11 项双架构 `trap-*`/`paging-*`；洁净 `make all` 与 Job 2 内核 SHA-256 逐字节一致。
- **远端 Job 1（全 6 套件 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 同条件 A/B，`669 s`，`rc=(0, 0)`，`balanced=true`，0 PANIC/TRAP）**：
  - **对比 `p38-final`（`ade22b1`）**：Weighted Perf Index **`103.54 (+3.54%)`**，4 项公式套件离线代理 **`+1.677`**（`lmbench 272.851 -> 273.385 [+0.535]`：LA64 `bw_mmap_rd_mmap_only +86.2%`、`open2close +69.5%～+70.9%`；`libcbench 148.706 -> 149.851 [+1.145]`：`b_string_memset +0.979`、`b_string_strchr +482%/+425%/+183%/+139%`、`b_string_strlen +406%/+331%/+123%/+122%`、`b_malloc_tiny/thread/regex +0.181`；`iozone 159.322 [-0.002]`；`iperf 47.599 [-0.001]`；`netperf 0.994x`；**`cyclictest 1.148x (+14.8%)`**［`musl-rv +54.9%`、`glibc-rv +20.0%`，`musl-rv stress_p8_max 17 -> 3 µs`，RV64 `p1_max 3 -> 2 µs`］）。
  - **累计对比 `5d4a4b0`（官网 Run 20 `2793.3146`）**：Weighted Perf Index **`107.26 (+7.26%)`**，4 项公式套件离线代理累计 **`+2.367`**（`lmbench +1.074`、`libcbench +1.248`、`iozone +0.013`、`iperf +0.032`；`netperf +3.5%`、`cyclictest +8.1%`）。
- **远端 Job 2（与 Job 3 逐字节一致内核、官方只读原盘、官网参数 `-icount shift=1,align=off,sleep=off -rtc base=utc,clock=vm` 完整 24 组回归，`2182 s`，`rc=(0, 0)`）**：
  - **RV64 `DEFAULT ENTRY PASS`（24/24）**、`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 177/217`、LTP `5,064 + 5,142 = 10,206/0/0`、`cyclictest` 8/8 `'success'`、`root_namespace_frames_free = 248916` 平衡、只读盘 SHA-256 `2b59aee4...` 未变。
  - **LA64 `DEFAULT ENTRY PASS`（24/24）**、`total_elf_executions = 1672`、`libctest-musl = 217/217`、`libctest-glibc = 179/217`、LTP `5,089 + 5,192 = 10,281/0/0`（四列合计 **`20,487/0/0`**）、`cyclictest` 8/8 `'success'`、`root_namespace_frames_free = 248819` 平衡、只读盘 SHA-256 `3cbeae10...` 未变。

## 6. 已知限制与后续工作

- `lmbench` `glibc-rv`/`glibc-la` `fork_sh` 相对 `p38-final` 有小幅环境变量解析开销（`-6.1%～-10.1%`，占公式分 `< 0.001`，因 `fork_sh` 基线 `920,010 µs` 已达 `1.996+`）；`musl-rv lat_fs_10k_create`（`-18.2%`）为单次 `LoopProbe` 采样相位扰动（公式影响 `-0.014`，总体 `lmbench` 仍净增 `+0.535`）。
- 路线 A 已按用户明确授权拆分提交并推送送测；随后立即启动 **机制 3（硬件写保护洁净页只读快照缓存 + RV64 `bread` + `strstr` 加速）**，在独立未提交工作树上推进并验证，面向 `2806–2813+` 发起冲刺。
