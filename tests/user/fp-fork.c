/* Original RV64GC LP64D C user probe: real double/float ABI, compressed FP spills, fcsr, and fork isolation. */
typedef unsigned long word;

extern long fp_fork_exact_test(void);

static long call(long number, long x0, long x1, long x2, long x3) {
    register long a0 __asm__("a0") = x0;
    register long a1 __asm__("a1") = x1;
    register long a2 __asm__("a2") = x2;
    register long a3 __asm__("a3") = x3;
    register long a4 __asm__("a4") = 0;
    register long a5 __asm__("a5") = 0;
    register long a7 __asm__("a7") = number;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a5), "r"(a7) : "memory");
    return a0;
}

static void out(const char *text) {
    long length = 0;
    while (text[length]) ++length;
    call(64, 1, (long)text, length, 0);
}

__attribute__((noreturn)) static void end(long code) {
    call(93, code, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *message) {
    if (!condition) {
        out(message);
        end(99);
    }
}

static word double_bits(double v) {
    union { double d; word u; } x = { .d = v };
    return x.u;
}

static unsigned int float_bits(float v) {
    union { float f; unsigned int u; } x = { .f = v };
    return x.u;
}

/* Force compiler to preserve live doubles in fs0..fs3 across syscalls (emits c.fsdsp/c.fldsp under rv64gc). */
__attribute__((noinline))
static double spill_across_syscalls(double a, double b, double c, double d) {
    volatile double x = a * 1.5;
    call(172, 0, 0, 0, 0);
    volatile double y = b + c;
    call(124, 0, 0, 0, 0);
    volatile double z = d - 0.25;
    call(172, 0, 0, 0, 0);
    return x + y + z;
}

static unsigned long read_fcsr(void) {
    unsigned long v;
    __asm__ volatile("frcsr %0" : "=r"(v));
    return v;
}

static void write_fcsr(unsigned long v) {
    __asm__ volatile("fscsr %0" :: "r"(v));
}

__attribute__((noreturn)) void _start(void) {
    /* Verify C double/float LP64D ABI and compressed FP stack spills across syscalls. */
    double res = spill_across_syscalls(2.0, 3.5, 4.25, 1.75);
    require(double_bits(res) == double_bits(12.25), "FP FAIL: C double spill\n");

    float fsum = 1.25f + 2.5f;
    require(float_bits(fsum) == 0x40700000U, "FP FAIL: C float arithmetic\n");

    /* Verify rounding mode (RDN=2 vs RUP=3) and accrued fflags (NX=1, DZ=8). */
    write_fcsr(2 << 5); /* RDN */
    volatile double one = 1.0, three = 3.0, zero = 0.0;
    double down = one / three;
    unsigned long flags_down = read_fcsr();
    require((flags_down & 0xffUL) == ((2UL << 5) | 0x01UL), "FP FAIL: fcsr RDN+NX\n");

    write_fcsr(3 << 5); /* RUP */
    double up = one / three;
    require(double_bits(down) < double_bits(up), "FP FAIL: rounding mode did not affect division\n");

    volatile double inf = one / zero;
    (void)inf;
    unsigned long flags_dz = read_fcsr();
    require((flags_dz & 0x08UL) == 0x08UL, "FP FAIL: fcsr DZ flag\n");

    /* Verify fork inheritance and parent/child isolation for C double locals. */
    volatile double live_parent = 123.625;
    long pid = call(220, 17, 0, 0, 0);
    require(pid >= 0, "FP FAIL: C clone\n");
    if (pid == 0) {
        require(double_bits(live_parent) == double_bits(123.625), "FP FAIL: child C double\n");
        live_parent = -987.125;
        call(124, 0, 0, 0, 0);
        require(double_bits(live_parent) == double_bits(-987.125), "FP FAIL: child mutated double\n");
        end(5);
    }
    int status = -1;
    require(call(260, pid, (long)&status, 0, 0) == pid && status == (5 << 8), "FP FAIL: C child wait\n");
    require(double_bits(live_parent) == double_bits(123.625), "FP FAIL: C child changed parent double\n");

    /* Verify exact all-32 f0..f31 + fcsr fork inheritance, pipe wake, yield, and child fault isolation. */
    long exact = fp_fork_exact_test();
    require(exact == 0, "FP FAIL: exact 32-FPR fork/isolation failed\n");

    out("FP FORK/ISOLATION/RVC/ABI OK\nFP PROBE COMPLETE\n");
    end(0);
}
