# LA64 独立浮点条件码 FCC 上下文

Stage 3实测了32个FPR与FCSR0，却遗漏独立的FCC0..FCC7。比较指令写FCC，浮点分支读FCC；写FCSR不能代替保存FCC。局部在PLV0禁用FPU不等于切换后用户FCC已隔离。先修这一不变量再扩大原盘动态运行，避免把复杂程序中的错误分支误诊成文件/ABI故障。

## 选择与布局

只在LA UserContext末尾增加fcc: usize，bits0..7分别保存FCC0..7，高位零；fresh=0、Clone/Copy自然继承。大小528→536B，fcc offset528；PC/FCSR/FPR/GPR旧偏移不动。TrapFrame新增末字段fcc offset568，复用原尾部8B padding，总大小仍576B且16B对齐。Rust offset_of!/size_of!断言和global_asm参数约束两个汇编入口；不硬编码跨结构偏移。

trap先保存全部GPR，再仅在EUEN.FPE=1时读8个movcf2gr（单bit0/1）、左移合并至0..7，存可信帧。EUEN=0的内核/嵌套路径只写零槽，绝不执行FCC/FPR指令；随后仍无条件EUEN=0才进入Rust。to_user_context按值拷贝FCC，所有权独立于现场，fork两份快照不共享可变引用。

直接trap RESUME和owned resume_user均在FPE=1之后、GPR恢复之前恢复8个FCC，用临时GPR右移再movgr2cf读取最低位。fresh entry与unwind的zero_user_fp在FPE=1下清全部FCC，随后内核EUEN=0。继承/隔离/清理走原Family/Task RAII，不增新分配、锁、MM、FD或CSR策略。RV无相应FCC组，不修改RV上下文。

采用内部8bit打包而不是Linux用户信号ABI的8个byte；本项目尚无LA信号帧UAPI，不能把此布局冒充Linux sigcontext。没有引入懒FPU或向量支持，不声称SMP/信号帧/LSX/LASX全面兼容。来源仅核对Linux v6.12 arch/loongarch/kernel/fpu.S独立save/restore_fcc行为，代码独立实现；没有复制Linux宏或改vendor。

## 验证边界

[阶段](../stages/2026-11-24-la64-fcc.md)保存旧实际内核在本地QEMU9.2.1的fork/fresh反例，以及修后同盘/扩展5程序、原5项FPR回归和291host/四Clippy结果。固定服务器后来通过 WSL 入口完成原生 C 探针和相关回归，原始证据见阶段记录中的 run.3MtyghHn。本地与服务器快照分别记录。

服务器入口 la-fcc-probe/check 已实际编译并执行 C 探针（本机缺 LA 交叉 GCC）；本地用已有Rust汇编器生成独立的la64-fcc-local.S静态探针，不混称同一测试输入或LP64D C ABI验证。原FP回归仍用前次固定输入bytes。首次本地ELF因LLD额外VA0 PT_LOAD被拒，单独PHDR的自有本地链接脚本修正后才执行；拒绝日志保留，不改装载器或只读原测试。
