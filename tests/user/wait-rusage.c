/* Original LP64 wait4 probe. Uses the same raw ABI on RV64 and LA64. */
static long call(long number, long x0, long x1, long x2, long x3, long x4, long x5)
{
#if defined(__loongarch__)
    register long a0 asm("$a0") = x0, a1 asm("$a1") = x1, a2 asm("$a2") = x2;
    register long a3 asm("$a3") = x3, a4 asm("$a4") = x4, a5 asm("$a5") = x5;
    register long a7 asm("$a7") = number;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#else
    register long a0 asm("a0") = x0, a1 asm("a1") = x1, a2 asm("a2") = x2;
    register long a3 asm("a3") = x3, a4 asm("a4") = x4, a5 asm("a5") = x5;
    register long a7 asm("a7") = number;
    asm volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#endif
    return a0;
}

struct timeval { long sec, usec; };
struct rusage {
    struct timeval user, system;
    long maxrss;
    long other[13];
};
_Static_assert(sizeof(struct rusage) == 144, "LP64 rusage size");

static void out(const char *text)
{
    long length = 0;
    while (text[length]) {
        ++length;
    }
    call(64, 1, (long)text, length, 0, 0, 0);
}

static __attribute__((noreturn)) void end(long code)
{
    call(93, code, 0, 0, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *context)
{
    if (!condition) {
        out("WAIT4 FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static long fork(void)
{
    long pid = call(220, 17, 0, 0, 0, 0, 0);
    require(pid >= 0, "fork");
    return pid;
}

static long wait4(long pid, int *status, long flags, struct rusage *usage)
{
    return call(260, pid, (long)status, flags, (long)usage, 0, 0);
}

static long now_ns(void)
{
    long time[2];
    require(call(113, 1, (long)time, 0, 0, 0, 0) == 0, "clock_gettime");
    return time[0] * 1000000000L + time[1];
}

static long spawn_exit(long status)
{
    long pid = fork();
    if (pid == 0) {
        end(status);
    }
    return pid;
}

__attribute__((noreturn)) void _start(void)
{
    int pipefd[2];
    int status = -9;
    struct rusage usage = {{-9, -9}, {-9, -9}, -9, {-9}};
    require(call(59, (long)pipefd, 0, 0, 0, 0, 0) == 0, "pipe");
    long child = fork();
    if (child == 0) {
        char byte = 0;
        require(call(63, pipefd[0], (long)&byte, 1, 0, 0, 0) == 1 && byte == 's',
                "wait until parent tests WNOHANG");
        long grand = fork();
        if (grand == 0) {
            const long length = 128 * 4096;
            long map = call(222, 0, length, 3, 0x22, -1, 0);
            require(map > 0, "grandchild mmap");
            volatile char *data = (void *)map;
            for (long offset = 0; offset < length; offset += 4096) {
                data[offset] = 'z';
            }
            long stop = now_ns() + 5000000;
            while (now_ns() < stop) {
                for (volatile long work = 0; work < 5000; ++work) {}
            }
            require(call(215, map, length, 0, 0, 0, 0) == 0, "unmap before exit");
            end(5);
        }
        require(wait4(grand, &status, 0, 0) == grand && status == (5 << 8),
                "transfer waited descendant");
        end(7);
    }

    require(wait4(child, (void *)1, 1, (void *)1) == 0, "live WNOHANG ignores output");
    require(wait4(child, &status, 1, &usage) == 0 && status == -9 && usage.maxrss == -9,
            "WNOHANG leaves status and rusage unchanged");
    require(call(64, pipefd[1], (long)"s", 1, 0, 0, 0) == 1, "release child");
    require(wait4(child, &status, 0, &usage) == child && status == (7 << 8), "wait4 status");
    require(usage.user.sec >= 0 && usage.user.usec >= 0 && usage.user.usec < 1000000,
            "user timeval layout");
    require(usage.system.sec >= 0 && usage.system.usec >= 0 && usage.system.usec < 1000000,
            "system timeval layout");
    require(usage.user.sec > 0 || usage.user.usec > 1000, "measured CPU time");
    require(usage.maxrss >= 512 && usage.maxrss % 4 == 0, "waited descendant peak in KiB");
    for (long i = 0; i < 13; ++i) {
        require(usage.other[i] == 0, "unsupported counters zero");
    }
    require(wait4(child, (void *)1, 0, (void *)1) == -10, "ECHILD before touching output");

    child = spawn_exit(3);
    status = -9;
    require(wait4(child, &status, 0, (void *)1) == -14 && status == (3 << 8),
            "status before bad rusage");
    require(wait4(child, 0, 0, 0) == -10, "bad rusage consumed child");
    child = spawn_exit(4);
    usage.maxrss = -9;
    require(wait4(child, (void *)1, 0, &usage) == -14 && usage.maxrss == -9,
            "bad status leaves rusage untouched");
    require(wait4(child, 0, 0, 0) == -10, "bad status consumed child");
    require(call(57, pipefd[0], 0, 0, 0, 0, 0) == 0 &&
            call(57, pipefd[1], 0, 0, 0, 0, 0) == 0, "close pipe");
    out("WAIT4 RUSAGE AND REAP OK\n");
    end(0);
}
