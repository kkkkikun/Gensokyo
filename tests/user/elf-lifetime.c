/* Focused counterexample for large-ELF (~950 KiB) release before concurrent forks. */
typedef unsigned long word;

__asm__(".pushsection .pad,\"\",@progbits\n.zero 940000\n.popsection\n");

static long call(long n, long x0, long x1, long x2, long x3) {
    register long a0 __asm__("a0") = x0;
    register long a1 __asm__("a1") = x1;
    register long a2 __asm__("a2") = x2;
    register long a3 __asm__("a3") = x3;
    register long a4 __asm__("a4") = 0;
    register long a5 __asm__("a5") = 0;
    register long a7 __asm__("a7") = n;
    __asm__ volatile("ecall"
                     : "+r"(a0)
                     : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a5), "r"(a7)
                     : "memory");
    return a0;
}

static void out(const char *s) {
    long n = 0;
    while (s[n]) {
        ++n;
    }
    call(64, 1, (long)s, n, 0);
}

__attribute__((noreturn)) static void end(long code) {
    call(93, code, 0, 0, 0);
    for (;;) {}
}

static void require(int ok, const char *msg) {
    if (!ok) {
        out("LIFETIME FAIL ");
        out(msg);
        out("\n");
        end(99);
    }
}

void _start(void) {
    enum { CHILDREN = 36 };
    int p[2];
    require(call(59, (long)p, 0, 0, 0) == 0, "pipe2");

    long pids[CHILDREN];
    for (int i = 0; i < CHILDREN; ++i) {
        long child = call(220, 17, 0, 0, 0);
        require(child >= 0, "concurrent fork");
        if (child == 0) {
            require(call(57, p[1], 0, 0, 0) == 0, "child close writer");
            char token = 0;
            require(call(63, p[0], (long)&token, 1, 0) == 1 && token == 'x', "child barrier read");
            end(10 + i);
        }
        pids[i] = child;
    }

    require(call(57, p[0], 0, 0, 0) == 0, "parent close reader");
    for (int i = 0; i < CHILDREN; ++i) {
        char token = 'x';
        require(call(64, p[1], (long)&token, 1, 0) == 1, "parent barrier wake");
    }
    require(call(57, p[1], 0, 0, 0) == 0, "parent close writer");

    for (int i = 0; i < CHILDREN; ++i) {
        int status = 0;
        long got = call(260, pids[i], (long)&status, 0, 0);
        require(got == pids[i] && status == ((10 + i) << 8), "wait concurrent child");
    }

    out("ABI elf lifetime 36 concurrent forks OK\n");
    end(0);
}
