/* Freestanding RV64/LA64 check of the 64 KiB initial user stack.
 * Syscall conventions follow the project's la64-itimer.c. */
static long call(long number, long x0, long x1, long x2, long x3)
{
#if defined(__riscv)
    register long a0 asm("a0") = x0;
    register long a1 asm("a1") = x1;
    register long a2 asm("a2") = x2;
    register long a3 asm("a3") = x3;
    register long a4 asm("a4") = 0;
    register long a5 asm("a5") = 0;
    register long a7 asm("a7") = number;
    asm volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
    return a0;
#else
    register long a0 asm("$a0") = x0;
    register long a1 asm("$a1") = x1;
    register long a2 asm("$a2") = x2;
    register long a3 asm("$a3") = x3;
    register long a4 asm("$a4") = 0;
    register long a5 asm("$a5") = 0;
    register long a7 asm("$a7") = number;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
    return a0;
#endif
}

static void out(const char *text)
{
    long length = 0;
    while (text[length]) {
        ++length;
    }
    call(64, 1, (long)text, length, 0);
}

static __attribute__((noreturn)) void end(long code)
{
    call(93, code, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *context)
{
    if (!condition) {
        out("STACK FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}


/* Pass the untouched entry SP in argument zero before the C prologue.
 * Both ABIs enter with a 16-byte aligned stack. The tail branch has no
 * return address because run() always exits or replaces the process. */
#if defined(__riscv)
asm(".text\n.global _start\n_start: mv a0, sp\n j run");
#else
asm(".text\n.global _start\n_start: move $a0, $sp\n b run");
#endif

enum { PAGE = 4096, LENGTH = 3 * PAGE + 17 };
static char argument[LENGTH + 1];
static const char path[] = "/musl/basic/exec_stack";

__attribute__((noreturn)) void run(unsigned long *initial)
{
    require(((unsigned long)initial & 15) == 0, "alignment");
    if (initial[0] == 2) {
        const char *arg = (const char *)initial[2];
        const char *env = (const char *)initial[4];
        require(initial[3] == 0 && initial[5] == 0, "vector ends");
        for (int i = 0; i < LENGTH; ++i)
            require(arg[i] == 'a' + i % 26, "argument bytes");
        require(arg[LENGTH] == 0 && env[0] == 'K' && env[1] == '=' &&
                env[2] == 'v' && env[3] == 0, "terminators");
        out("STACK EXEC OK\n");
        end(0);
    }
    /* SYS_brk returns the current break on failure. Reuse dirty pages
     * across a shrink and regrow, covering several demand-zero batches. */
    long brk = call(214, 0, 0, 0, 0);
    long base = (brk + PAGE - 1) & -PAGE;
    long limit = base + 83 * PAGE;
    volatile unsigned char *heap = (volatile unsigned char *)base;
    require(brk > 0, "initial break");
    for (int pass = 0; pass < 2; ++pass) {
        require(call(214, limit, 0, 0, 0) == limit, "grow");
        for (long i = 0; i < limit - base; ++i) {
            require(heap[i] == 0, "heap zero");
            heap[i] = 0xa5;
        }
        require(call(214, brk, 0, 0, 0) == brk, "shrink");
    }
    out("HEAP ZERO OK\n");
    /* These pages are inside the reserved stack but below the current SP.
     * A write before fork and a first touch after fork must both be private. */
    volatile unsigned char *low = (volatile unsigned char *)(0x40000000UL - 16 * PAGE);
    require(low[0] == 0, "fresh");
    low[0] = 41;
    long pid = call(220, 17, 0, 0, 0);
    require(pid >= 0, "fork");
    if (!pid) {
        require(low[0] == 41 && low[8 * PAGE] == 0, "child contents");
        low[0] = 42;
        low[8 * PAGE] = 43;
        end(0);
    }
    int status = -1;
    require(call(260, pid, (long)&status, 0, 0) == pid && !status, "wait");
    require(low[0] == 41 && low[8 * PAGE] == 0, "private");
    out("STACK FORK OK\n");
    for (int i = 0; i < LENGTH; ++i)
        argument[i] = 'a' + i % 26;
    const char *argv[] = {path, argument, 0};
    const char *envp[] = {"K=v", 0};
    call(221, (long)path, (long)argv, (long)envp, 0);
    require(0, "execve");
    end(99);
}
