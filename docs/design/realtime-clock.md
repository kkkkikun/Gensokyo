# RTC 实时时钟与绝对等待

Phase 2e 的原盘 `stat` 用例把 ext4 的 Unix 文件时间戳与内核开机经过时间比较。旧的 futex 解码也把带 `FUTEX_CLOCK_REALTIME` 的绝对截止点当作单调时间，原探针恰好用同一错误基准构造请求。

`rtc.rs` 在已验证的 MMIO 映射与设备初始化后获取一次 UTC 样本，并取设备读取前后单调计数的中点作为锚点。RV64 Goldfish 的低字锁存高字，保留样本的纳秒字段，计数频率沿用 DTB。LA64 LS7A 按双读年份确认日历样本，并把已校验日期转换为 Unix 整秒，计数频率沿用 CPUCFG/DTB。两架构的 `RTC_RD_TIME` 继续直接读设备，返回同一 36 字节日历布局。

`wall_clock.rs` 在启动阶段一次性发布计数配对，`time.rs` 用经过的单调 tick 推进 Unix 时间。该路径供 `gettimeofday`、`CLOCK_REALTIME`、既有 coarse alias 以及 `utimensat` 的当前时间使用。无有效 RTC 样本时，保留启动经过时间的回退。单调、粗略单调、BOOTTIME、uptime、CPU 核算与相对等待各自继续使用原计数原点。

`clock_nanosleep(TIMER_ABSTIME)` 按参数时钟解释绝对时间。futex 解码区分相对 `FUTEX_WAIT`、单调绝对 `FUTEX_WAIT_BITSET`、带 `FUTEX_CLOCK_REALTIME` 的 Unix 绝对截止点。最终等待状态只保存单调 tick。经过的 realtime 截止点钳到锚点 tick，未来截止点向上取整，超出可表示范围返回错误。等待字不匹配时仍先验证非空超时输入。运行时没有校时接口或二次同步，LA64 样本的整秒分辨率限制初始对齐精度。

本阶段用定向串口定位了原盘条件变量调用 `FUTEX_REQUEUE` 时的失败，后续已实现 [普通重排](futex-requeue.md)。[阶段记录与复现](../stages/2026-11-26-realtime.md)
