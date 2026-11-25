/* Original scheduler/procfs integration probe (LA64 and RV64 raw ABI). */
static long call(long number, long x0, long x1, long x2, long x3)
{
#if defined(__loongarch__)
    register long a0 asm("$a0") = x0, a1 asm("$a1") = x1, a2 asm("$a2") = x2;
    register long a3 asm("$a3") = x3, a4 asm("$a4") = 0, a5 asm("$a5") = 0;
    register long a7 asm("$a7") = number;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#else
    register long a0 asm("a0") = x0, a1 asm("a1") = x1, a2 asm("a2") = x2;
    register long a3 asm("a3") = x3, a4 asm("a4") = 0, a5 asm("a5") = 0;
    register long a7 asm("a7") = number;
    asm volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#endif
    return a0;
}

static void out(const char *text)
{
    long n = 0;
    while (text[n]) {
        ++n;
    }
    call(64, 1, (long)text, n, 0);
}

static __attribute__((noreturn)) void end(long code)
{
    call(93, code, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *context)
{
    if (!condition) {
        out("PROC STAT FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static long open_stat(long pid, long flags)
{
    const char *prefix = "/proc/";
    const char *suffix = "/stat";
    char path[32], digits[16];
    long n = 0, d = 0;
    require(pid > 0, "pid");
    while (*prefix) {
        path[n++] = *prefix++;
    }
    while (pid) {
        digits[d++] = '0' + pid % 10;
        pid /= 10;
    }
    while (d > 0) {
        path[n++] = digits[--d];
    }
    while (*suffix) {
        path[n++] = *suffix++;
    }
    path[n] = 0;
    return call(56, -100, (long)path, flags, 0);
}

static long read_number(const char **cursor)
{
    long value = 0;
    const char *text = *cursor;
    require(*text >= '0' && *text <= '9', "stat decimal");
    while (*text >= '0' && *text <= '9') {
        value = value * 10 + (*text++ - '0');
    }
    *cursor = text;
    return value;
}

static char read_stat(long fd, long pid, long parent)
{
    const char *name = " (proc_stat_probe) ";
    char bytes[96];
    long len = call(67, fd, (long)bytes, sizeof(bytes) - 1, 0);
    require(len > 0 && len < (long)sizeof(bytes), "stat read");
    bytes[len] = 0;
    const char *next = bytes;
    require(read_number(&next) == pid, "stat pid");
    while (*name) {
        require(*next++ == *name++, "stat inherited comm");
    }
    char state = *next++;
    require(state == 'R' || state == 'S' || state == 'Z', "state letter");
    require(*next++ == ' ', "stat fields");
    require(read_number(&next) == parent, "stat ppid");
    return state;
}

static long await_state(long pid, long parent, char state)
{
    long fd = open_stat(pid, 0);
    require(fd >= 0, "open live stat");
    for (long tries = 0; tries < 256; ++tries) {
        if (read_stat(fd, pid, parent) == state) {
            return fd;
        }
        call(124, 0, 0, 0, 0);
    }
    require(0, "scheduler state did not change");
    return -1;
}

static long fork(void)
{
    long pid = call(220, 17, 0, 0, 0);
    require(pid >= 0, "fork");
    return pid;
}

static void close(long fd)
{
    require(call(57, fd, 0, 0, 0) == 0, "close");
}

struct timespec {
    long sec, nsec;
};

static long clock_ns(long clock)
{
    struct timespec now;
    require(call(113, clock, (long)&now, 0, 0) == 0, "clock_gettime");
    return now.sec * 1000000000L + now.nsec;
}

static long clock_sleep(long clock, long flags, const struct timespec *request,
                        struct timespec *remaining)
{
    return call(115, clock, flags, (long)request, (long)remaining);
}

static void test_clock_environment(void)
{
    const char *path = "/proc/cpuinfo";
    long fd = call(56, -100, (long)path, 0, 0);
    require(fd >= 0, "open cpuinfo");
    char bytes[128];
    long len = call(63, fd, (long)bytes, sizeof(bytes) - 1, 0);
    require(len > 0 && len < (long)sizeof(bytes), "read cpuinfo");
    bytes[len] = 0;
    char extra;
    require(call(63, fd, (long)&extra, 1, 0) == 0, "cpuinfo EOF");
    close(fd);
    require(call(56, -100, (long)path, 1, 0) == -30, "cpuinfo read-only");
    const char *cursor = bytes;
#if defined(__loongarch__)
    const char *prefix = "processor\t: 0\narchitecture\t: loongarch64\ntimebase\t: ";
#else
    const char *prefix = "processor\t: 0\narchitecture\t: riscv64\ntimebase\t: ";
#endif
    while (*prefix) {
        require(*cursor++ == *prefix++, "cpuinfo architecture");
    }
    long frequency = read_number(&cursor);
    require(frequency > 0 && *cursor == '\n', "cpuinfo timebase");
    long expected = 1000000000L / frequency + (1000000000L % frequency != 0);
    struct timespec resolution;
    require(call(114, 1, (long)&resolution, 0, 0) == 0, "clock_getres");
    require(resolution.sec * 1000000000L + resolution.nsec == expected,
            "resolution matches hardware tick");
    require(call(114, 1, 0, 0, 0) == 0, "resolution null");
    require(call(114, 123, 0, 0, 0) == -22, "resolution bad clock with null");
    require(call(114, 0, 1, 0, 0) == -14, "resolution bad destination");
    out("CPUINFO AND CLOCK RESOLUTION OK\n");
}

static void test_clock_sleep(long me)
{
    const struct timespec zero = {0, 0};
    const struct timespec negative = {-1, 0};
    const struct timespec bad_nsec = {0, 1000000000L};
    const struct timespec too_long = {__LONG_MAX__, 0};
    struct timespec remaining = {11, 22};
    require(clock_sleep(123, 0, &zero, 0) == -22, "unknown clock");
    require(clock_sleep(4, 0, &zero, 0) == -95, "raw monotonic cannot sleep");
    require(clock_sleep(0, 0, &negative, 0) == -22, "negative seconds");
    require(clock_sleep(0, 0, &bad_nsec, 0) == -22, "invalid nanoseconds");
    require(clock_sleep(0, 0, &too_long, 0) == -75, "deadline overflow");
    require(clock_sleep(0, 0, 0, 0) == -14, "unmapped request");
    require(clock_sleep(0, 0, &zero, &remaining) == 0, "zero relative");
    require(clock_sleep(1, 1, &zero, (struct timespec *)1) == 0, "past deadline");
    const long target = clock_ns(1) + 5000000;
    const struct timespec absolute = {target / 1000000000L, target % 1000000000L};
    require(clock_sleep(1, 1, &absolute, &remaining) == 0 && clock_ns(1) >= target,
            "future absolute deadline");
    require(remaining.sec == 11 && remaining.nsec == 22, "success does not change rem");

    long child = fork();
    if (child == 0) {
        const struct timespec delay = {0, 250000000};
        long start = clock_ns(1);
        require(clock_sleep(0, 0, &delay, &remaining) == 0, "relative sleep");
        long elapsed = clock_ns(1) - start;
        require(elapsed >= delay.nsec, "relative sleep ended early");
        require(remaining.sec == 11 && remaining.nsec == 22, "relative rem untouched");
        end(0);
    }
    close(await_state(child, me, 'S'));
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0,
            "sleeping child resumed and reaped");

    child = fork();
    if (child == 0) {
        const struct timespec long_delay = {10, 0};
        clock_sleep(1, 0, &long_delay, 0);
        require(0, "killed sleep returned");
    }
    close(await_state(child, me, 'S'));
    require(call(129, child, 9, 0, 0) == 0, "kill sleeping child");
    require(call(260, child, (long)&status, 0, 0) == child && status == 9,
            "sleep deadline discarded on exit");
    out("CLOCK SLEEP RELATIVE ABSOLUTE CONCURRENT AND KILL OK\n");
}

__attribute__((noreturn)) void _start(void)
{
    long me = call(172, 0, 0, 0, 0);
    long parent = call(173, 0, 0, 0, 0);
    long fd = open_stat(me, 0);
    require(fd >= 0 && read_stat(fd, me, parent) == 'R', "current task runnable");
    close(fd);
    require(open_stat(me, 1) == -30, "stat read-only");

    int pipefd[2];
    require(call(59, (long)pipefd, 0, 0, 0) == 0, "pipe");
    long child = fork();
    if (child == 0) {
        char byte = 0;
        require(call(63, pipefd[0], (long)&byte, 1, 0) == 1 && byte == 'p', "pipe wake");
        close(await_state(me, parent, 'S'));
        out("PROC PARENT WAIT S OK\n");
        end(0);
    }
    fd = await_state(child, me, 'S');
    require(call(64, pipefd[1], (long)"p", 1, 0) == 1, "release child");
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "wait child");
    close(fd);
    close(pipefd[0]);
    close(pipefd[1]);

    child = fork();
    if (child == 0) {
        end(23);
    }
    fd = await_state(child, me, 'Z');
    require(call(260, child, (long)&status, 0, 0) == child && status == (23 << 8),
            "reap zombie");
    char byte;
    require(call(67, fd, (long)&byte, 1, 0) == -2, "old fd stops after reap");
    close(fd);
    require(open_stat(child, 0) == -2, "reaped PID no longer exists");
    out("PROC STAT R S Z AND REAP OK\n");
    test_clock_environment();
    test_clock_sleep(me);
    end(0);
}
