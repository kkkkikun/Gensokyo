# 2026-11-24 LA64 FAT32 挂载与原盘设备核对

## 原测例和设备

固定 pre-20250615 原 ELF 和 checker 源 `4b40ee92e8b594fb20e3957ebc2f79ad43aca538`。原 `mount.c` 和 `umount.c` 默认 `/dev/vda2`、`./mnt`、`vfat`，flags=0、data=NULL。原 LA 盘的两套 run-all.sh 以无参数方式执行。两个目标目录均存在。服务器只读检查原盘 SHA `1aa79d03cf41e2a80ae4ed43771101c1e67ec8db41c3c20b77792fe6b1b85b50`，字节 446–511 全零，LBA1 GPT 头位置为零，整盘偏移 1080 为 ext4 magic 53 ef。上一轮串口发现 1 块设备，官方命令未接第二个盘。因此原输入中没有能作为第二主分区的 FAT32。证据在 `logs/la-mount-official-layout.log` 和前轮 `run.9jJcMAvI` 原串口。

## 实现

见[设计](../design/vfat-mount.md)。首盘接受整盘 ext4 或经验证的 MBR 第一主分区 ext4。挂载源名按真实主分区槽解释，按 FAT32 BPB、设备范围与卷内链解析实际文件。打开的文件保留卷引用，普通卸载拒绝仍有 FD 或 cwd 的挂载。通过 `ReadOnlyProc` 校验可见目标并转发；验证完成才替换挂载状态。实现共享于 RV 和 LA。首版边界为单一只读挂载、512 字节扇区、ASCII 短名和有界链读取，无新增第三方代码或 unsafe。

## 定向服务器与失败留存

固定镜像 `docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58`，8 CPU/16 GiB、离线非特权、QEMU 10.0.2、nightly-2025-05-20、guest 1 GiB/smp1。以下均由 WSL 既有入口自动串行。

- 首版 `vfat-mount-check` `run.x5o3AM2m`（归档 `a971a56efb2506bca89da7ede243401ccb55b9361e2c28a283d1ab5beca5e605`）任务 1/取回 0。probe 首个不存在分区断言失败，已由调用链核对发现 `ReadOnlyProc` 漏转发，走到 trait 默认不支持路径。失败日志与原镜像保留。
- 修复版 `run.acoXB2xA`（归档 `f5f3d27500d41119edf462502935e61f2013d953c08c6d3cf2000b56b06a860f`）任务和取回均 0。293 宿主、四组 Clippy、双架构 contest-boot 和 vfat 定向通过。实际 LA 串口 `logs/vfat-mount.mk4r54CB/serial.log` 中 probe exit0、unknown0、帧与最终命名空间堆平衡。实际跨 3 个不连续簇读、seek 后跨簇区间、子目录、短名、getdents、`..`、被覆盖文件和卸载后恢复均核对。无分区、坏 BPB、循环 FAT、错误类型、非目录、/proc 保护、写尝试、误卸载、dup 与 cwd 阻止卸载和再次挂载均覆盖。探针镜像前后 SHA 相同。
- 复测完成后用本机 `fsck.fat -n` 审计单独提取的干净 fixture。首版生成器的 FSInfo 末尾签名位置及卷标签不一致。修正生成器后只读核验通过，5 个记录、7/128992 簇。原有故意循环的 adversarial 盘仍作为内核负例，未借用 fsck 修复其内容。干净检查见 `logs/vfat-fixture-audit.x2HAchAL/fsck.log`。生成器修正是输入修正，内核字节未改。

定向 run 的默认内核 SHA 为 RV `4e2be0ce2db7363004b99d1f39bef9b70b7e93e08f58a88ffa2ce4f9e4b2ab9b` 和 LA `49e1c0e48bf9fecd4b056c7e2207c5c37ab5ad7662895d827b2fb156b95f8a78`。本机 Python 回归 29 项通过。

## 发布输入复测

原盘保持单盘原布局，`bash scripts/remote.sh la-platform-probe run.RDUEbjw6` 得 `run.Zi43N1tT`，dirty 归档 `e398bfaddf3a87ee021c7fa85e7ad8f8c15c14dcdbdd29e93d9d0a8ab6748e4d`。任务和取回均 0，两架构默认产物与定向门一致。原始串口、SHA 和逐项观察在 `logs/platform-probe.npt1gKGx/`。66 个 ELF 全部执行，64 exit0、2 非零退出，完整性问题为空，资源平衡、未知调用为零。两组的四次 mount 均返回 -2（ENOENT），测例的卸载分支没有触达。固定 checker `adjudication-3e2f9dc4` 各 30/32，仍仅 mount/umount 失败，原盘 SHA 前后等于既有值。checker 退出 1 对应保留失败。

单独的双分区夹具，`bash scripts/remote.sh la-platform-vfat run.RDUEbjw6` 得 `run.ICi5NVMs`，dirty 归档 `9af22c4f87a20efd3fed288799823ae90be2b900eaef71f90ecd65bacb02a369`。任务和取回均 0，两架构内核字节与原盘和定向门一致。第一分区起始 LBA 2048、长 8388608 扇区，内容与原盘整个 ext4 字节一致，已读回验证其 SHA。第二分区起始 LBA 8390656、长 131072 扇区，为自有 FAT32。以只读模式使用同样的 LA QEMU 设备。夹具前后 SHA 同为 `2be8949769ed771a381dc738f3208c038ed5282024227f958d947ad5d98c577d`。

夹具的 `logs/platform-probe.fCYDKwYV/` 原始串口 SHA `a39a976ba2f9bf343f58c24ad4ef4f493b934ad618d04b97dc4c1d1d3b6aeb64`。与原盘同 66 条路径、12 个抽查原 ELF 字节一致。66 个 ELF 全 exit0、无未知调用或故障、完整性问题为空且资源平衡。`mount` 和 `umount` 在两组均实际完成挂载与卸载，固定 checker `adjudication-4a354dbf` 退出 0，**两组各 32/32**。该结果属于带真实 FAT32 第二分区的夹具。官方原盘仍是每组 30/32。

未提交平台。没有运行 RV 原盘或全 LTP，RV 探查保留宿主与静态启动回归。本轮未暂存、提交或推送。提交草案 `feat(fs): mount validated FAT32 partitions read-only`。
