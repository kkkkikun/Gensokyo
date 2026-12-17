/* Original scheduler/procfs integration probe (LA64 and RV64 raw ABI). */
static long call6(long number, long x0, long x1, long x2, long x3, long x4, long x5)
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

static long call5(long number, long x0, long x1, long x2, long x3, long x4)
{
    return call6(number, x0, x1, x2, x3, x4, 0);
}

static long call(long number, long x0, long x1, long x2, long x3)
{
    return call5(number, x0, x1, x2, x3, 0);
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

static void test_realtime_clock(void)
{
    const long second = 1000000000L;
    long start = clock_ns(0);
    long ticks = clock_ns(1);
    long coarse = clock_ns(5);
    long timeval[2];
    require(call(169, (long)timeval, 0, 0, 0) == 0, "RTC gettimeofday");
    require(timeval[1] >= 0 && timeval[1] < 1000000L, "normalized realtime timeval");
    long now = clock_ns(0);
    long microseconds = timeval[0] * second + timeval[1] * 1000;
    require(start / second >= 1609459200L && ticks / second < 86400,
            "RTC Unix timestamp separate from monotonic time");
    require(start <= coarse && coarse <= now && start <= microseconds + 999 && microseconds <= now,
            "realtime aliases and gettimeofday agree");

    const struct timespec zero = {0, 0};
    require(clock_sleep(0, 1, &zero, (struct timespec *)1) == 0, "past absolute realtime sleep");
    long target = now + 20 * 1000 * 1000L;
    const struct timespec absolute = {target / second, target % second};
    require(clock_sleep(0, 1, &absolute, (struct timespec *)1) == 0 && clock_ns(0) >= target,
            "absolute realtime sleep uses Unix deadline");
    out("RTC REALTIME TIMEVAL AND ABSOLUTE SLEEP OK\n");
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

static void set_action(long number, long handler)
{
    const long action[3] = {handler, 0, 0};
    require(call(134, number, (long)action, 0, 8) == 0, "signal disposition");
}

static void test_default_signals(long me, long supervisor)
{
    const long sigint = 2, sigterm = 15;
    const long term_bit = 1L << (sigterm - 1);
    require(call(129, supervisor, sigterm, 0, 0) == -1, "supervisor protected");
    long child = fork();
    if (child == 0) {
        const struct timespec delay = {10, 0};
        require(call(154, 0, 0, 0, 0) == 0, "sleeping child leads a group");
        clock_sleep(1, 0, &delay, 0);
        require(0, "terminated sleep returned");
    }
    close(await_state(child, me, 'S'));
    require(call(129, -child, sigterm, 0, 0) == 0, "TERM sent to sleeping group");
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == sigterm,
            "TERM sleep wait status");

    int pipefd[2];
    require(call(59, (long)pipefd, 0, 0, 0) == 0, "signal test pipe");
    child = fork();
    if (child == 0) {
        set_action(sigint, 1);
        require(call(135, 0, (long)&term_bit, 0, 8) == 0, "block TERM");
        char byte = 0;
        require(call(63, pipefd[0], (long)&byte, 1, 0) == 1 && byte == 'p',
                "masked target completes pipe read");
        out("MASKED TERM REACHED UNBLOCK\n");
        call(135, 1, (long)&term_bit, 0, 8);
        require(0, "unmasking pending TERM returned to user");
    }
    close(await_state(child, me, 'S'));
    require(call(129, child, sigint, 0, 0) == 0, "ignored INT");
    require(call(129, child, sigterm, 0, 0) == 0, "blocked TERM");
    require(call(260, child, 0, 1, 0) == 0, "masked child remains alive");
    require(call(64, pipefd[1], (long)"p", 1, 0) == 1, "resume masked child");
    require(call(260, child, (long)&status, 0, 0) == child && status == sigterm,
            "pending TERM wait status");
    close(pipefd[0]);
    close(pipefd[1]);

    child = fork();
    if (child == 0) {
        call(129, call(172, 0, 0, 0, 0), sigint, 0, 0);
        require(0, "self SIGINT returned");
    }
    close(await_state(child, me, 'Z'));
    require(call(129, child, sigterm, 0, 0) == 0, "zombie PID accepts signal send");
    require(call(260, child, (long)&status, 0, 0) == child && status == sigint,
            "zombie wait status stays SIGINT");
    require(call(129, child, sigterm, 0, 0) == -3, "reaped PID gone");
    out("DEFAULT TERM INT MASK IGNORE REAP OK\n");
}

static volatile long signal_count, signal_sender;
static volatile int corrupt_signal_pc;
static const long handler_mask = 1L << (15 - 1);

static void set_f0(unsigned long value)
{
#if defined(__loongarch__)
    asm volatile("movgr2fr.d $f0, %0" :: "r"(value));
#else
    asm volatile(".option push\n.option arch,+d\nfmv.d.x f0,%0\n.option pop" :: "r"(value));
#endif
}

static unsigned long get_f0(void)
{
    unsigned long value;
#if defined(__loongarch__)
    asm volatile("movfr2gr.d %0, $f0" : "=r"(value));
#else
    asm volatile(".option push\n.option arch,+d\nfmv.x.d %0,f0\n.option pop" : "=r"(value));
#endif
    return value;
}

static void catch_int(int signal, const int *info, unsigned char *ucontext)
{
    require(signal == 2 && info[0] == 2 && info[2] == 0 && info[5] == 0,
            "SIGINT siginfo");
    require((const unsigned char *)info + 128 == ucontext && !((long)info & 15),
            "siginfo and ucontext frame alignment");
    long mask = 0;
    require(call(135, 0, 0, (long)&mask, 8) == 0
            && mask == (handler_mask | (1L << (2 - 1))), "handler mask");
    long restorer = (long)__builtin_return_address(0);
    require(call(226, restorer & -4096L, 4096, 3, 0) == -13, "RX restorer protected");
    signal_sender = info[4];
    ++signal_count;
    set_f0(0);
    if (corrupt_signal_pc) {
        // Both Linux ucontexts align mcontext to offset 176. Its first
        // machine word is PC. An unmapped address must never be resumed.
        *(unsigned long *)(ucontext + 176) = 0;
    }
}

static void test_caught_sigint(long me, long parent)
{
    // SA_SIGINFO | SA_RESTART: clock_nanosleep must never restart.
    const long action[3] = {(long)catch_int, 0x10000004, handler_mask};
    require(call(134, 2, (long)action, 0, 8) == 0, "register captured INT");
    for (long mode = 0; mode < 4; ++mode) {
        long child = fork();
        if (child == 0) {
            close(await_state(me, parent, 'S'));
            require(call(129, me, 2, 0, 0) == 0, "send caught INT");
            end(0);
        }
        const long start = clock_ns(1);
        const long target = start + 3000000000L;
        const struct timespec request = mode == 1
            ? (struct timespec){target / 1000000000L, target % 1000000000L}
            : (struct timespec){3, 0};
        struct timespec remain = {99, 99};
        struct timespec *output = mode == 2 ? (struct timespec *)1 : &remain;
        const unsigned long fp = 0x3ff0000000000000UL;
        set_f0(fp);
        long result = mode == 3
            ? call(101, (long)&request, (long)output, 0, 0)
            : clock_sleep(1, mode == 1, &request, output);
        require(get_f0() == fp, "sigreturn preserves scalar FP");
        require(result == (mode == 2 ? -14 : -4), "interrupted sleep return");
        require(clock_ns(1) < target, "caught INT interrupts before deadline");
        require(signal_count == mode + 1 && signal_sender == child, "handler ran with actual sender");
        if (mode == 0 || mode == 3) {
            long ns = remain.sec * 1000000000L + remain.nsec;
            require(ns > 0 && ns <= 3000000000L && remain.nsec < 1000000000L,
                    "relative remainder");
        } else if (mode == 1) {
            require(remain.sec == 99 && remain.nsec == 99, "absolute remainder untouched");
        }
        long mask = -1;
        require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == 0, "sigreturn restores mask");
        int status = -1;
        require(call(260, child, (long)&status, 0, 0) == child && !status, "signal sender reaped");
    }
    for (int kind = 0; kind < 2; ++kind) {
        long child = fork();
        if (!child) {
            if (kind == 0) {
                call(139, 0, 0, 0, 0);
            } else {
                corrupt_signal_pc = 1;
                call(129, call(172, 0, 0, 0, 0), 2, 0, 0);
            }
            require(0, "bad sigreturn resumed");
        }
        int status = -1;
        require(call(260, child, (long)&status, 0, 0) == child && status == 11,
                "malformed signal frame SIGSEGV");
    }
    out("SIGINT FRAME SIGRETURN EINTR REMAINDER AND BAD FRAME OK\n");
}

static void test_empty_ppoll(long me, long parent)
{
    const long sigint_bit = 1L << (2 - 1);
    const long empty = 0;
    require(call(135, 0, (long)&sigint_bit, 0, 8) == 0, "block during ppoll setup");
    require(call5(73, 0, 0, 1, 0, 0) == -14, "ppoll bad timeout");
    require(call5(73, 0, 0, 0, 1, 8) == -14, "ppoll bad mask");
    require(call5(73, 0, 0, 0, (long)&empty, 9) == -22, "ppoll bad mask size");
    require(call5(73, 0, 1, 0, 0, 0) == -14, "ppoll bad pollfd address");
    const struct timespec invalid = {0, 1000000000L};
    require(call5(73, 0, 0, (long)&invalid, 0, 0) == -22, "ppoll invalid timespec");
    const struct timespec zero = {0, 0};
    require(call5(73, 1, 0, (long)&zero, 0, 9) == 0, "empty fd set and absent mask");

    struct timespec timeout = {0, 20000000L};
    long start = clock_ns(1), mask = 0;
    require(call5(73, 0, 0, (long)&timeout, (long)&empty, 8) == 0, "ppoll timed wait");
    require(clock_ns(1) - start >= 20000000L && !timeout.sec && !timeout.nsec,
            "ppoll true deadline and writeback");
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == sigint_bit,
            "timeout restores saved mask");

    long page = call(222, 0, 4096, 3, 0x22);
    require(page > 0, "mapped timeout page");
    volatile struct timespec *readonly = (volatile struct timespec *)page;
    *readonly = (struct timespec){0, 1000000L};
    require(call(226, page, 4096, 1, 0) == 0, "read-only timeout page");
    require(call5(73, 0, 0, page, 0, 0) == 0 && readonly->nsec == 1000000L,
            "timeout copyout failure preserves result");
    require(call(215, page, 4096, 0, 0) == 0, "free timeout page");

    long before = signal_count;
    require(call(129, me, 2, 0, 0) == 0 && call(129, me, 2, 0, 0) == 0
            && signal_count == before, "pending INT coalesces");
    timeout = (struct timespec){2, 0};
    require(call5(73, 0, 0, (long)&timeout, (long)&empty, 8) == -4,
            "ppoll temporary mask admits pending INT");
    require(signal_count == before + 1 && signal_sender == me, "one pending signal delivered");
    long remain = timeout.sec * 1000000000L + timeout.nsec;
    require(remain > 0 && remain <= 2000000000L, "interrupted ppoll timeout writeback");
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == sigint_bit,
            "sigreturn restores original ppoll mask");

    long child = fork();
    if (!child) {
        close(await_state(me, parent, 'S'));
        require(call(129, me, 2, 0, 0) == 0, "interrupt indefinite ppoll");
        end(0);
    }
    require(call5(73, 0, 0, 0, (long)&empty, 8) == -4, "indefinite ppoll is interruptible");
    require(signal_count == before + 2 && signal_sender == child, "ppoll sender");
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == sigint_bit,
            "indefinite wait restores mask");
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && !status, "reap ppoll sender");
    require(call(135, 1, (long)&sigint_bit, 0, 8) == 0, "unblock after ppoll");

    child = fork();
    if (!child) {
        close(await_state(me, parent, 'S'));
        require(call(129, me, 2, 0, 0) == 0, "queue while temporarily blocked");
        end(0);
    }
    timeout = (struct timespec){0, 500000000};
    require(call5(73, 0, 0, (long)&timeout, (long)&sigint_bit, 8) == 0
            && signal_count == before + 3 && signal_sender == child,
            "restored mask delivers pending INT before timeout returns");
    require(call(260, child, (long)&status, 0, 0) == child && !status, "reap masked poll sender");
    out("EMPTY PPOLL TIMEOUT SIGNAL MASK AND REAP OK\n");
}

struct poll_entry {
    int fd;
    unsigned short events, revents;
};

enum {
    READABLE = 0x0001, WRITABLE = 0x0004, POLL_ERROR = 0x0008,
    HANGUP = 0x0010, BAD_FD = 0x0020,
};

static long poll_entries(struct poll_entry *fds, long count, struct timespec *timeout)
{
    return call5(73, (long)fds, count, (long)timeout, 0, 0);
}

static void empty_pipe(int fds[2])
{
    require(call(59, (long)fds, 0, 0, 0) == 0, "pipe for ppoll");
}

static void test_pipe_poll_states(void)
{
    int fds[2];
    empty_pipe(fds);
    struct timespec now = {0, 0};
    struct poll_entry test[] = {
        {fds[0], READABLE, 99}, {fds[1], WRITABLE, 99},
        {-1, 0xffff, 99}, {9000, 0, 99},
    };
    require(poll_entries(test, 4, &now) == 2 && test[0].revents == 0
            && test[1].revents == WRITABLE && test[2].revents == 0
            && test[3].revents == BAD_FD, "empty pipe and invalid fd masks");
    require(poll_entries(test, -1, &now) == -22, "pollfd count bound");
    struct poll_entry console = {1, WRITABLE, 99};
    require(poll_entries(&console, 1, &now) == -95 && console.revents == 99,
            "console readiness still unsupported");

    static const char full[4096] = {1};
    long poll_cap = call(25, fds[0], 1032, 0, 0);
    require(poll_cap >= 4096 && (poll_cap % 4096) == 0, "poll pipe capacity");
    for (long f = 0; f < poll_cap; f += sizeof(full)) {
        require(call(64, fds[1], (long)full, sizeof(full), 0) == sizeof(full), "fill pipe");
    }
    test[2] = (struct poll_entry){fds[0], READABLE, 0};
    require(poll_entries(test, 3, &now) == 2 && test[0].revents == READABLE
            && test[1].revents == 0 && test[2].revents == READABLE,
            "full pipe and duplicate poll entries");
    char byte = 0;
    require(call(63, fds[0], (long)&byte, 1, 0) == 1 && byte == 1,
            "poll does not consume pipe data");
    require(poll_entries(&test[1], 1, &now) == 1 && test[1].revents == WRITABLE,
            "one free byte makes writer ready");
    close(fds[0]);
    test[1].events = 0;
    require(poll_entries(&test[1], 1, &now) == 1 && test[1].revents == POLL_ERROR,
            "last reader close reports error without request");
    close(fds[1]);

    empty_pipe(fds);
    require(call(64, fds[1], (long)"x", 1, 0) == 1, "write tail before HUP");
    long duplicate = call(23, fds[1], 0, 0, 0);
    require(duplicate >= 0, "dup pipe writer");
    close(fds[1]);
    test[0] = (struct poll_entry){fds[0], READABLE, 0};
    require(poll_entries(test, 1, &now) == 1 && test[0].revents == READABLE,
            "duplicate writer keeps pipe live");
    close(duplicate);
    require(poll_entries(test, 1, &now) == 1 && test[0].revents == (READABLE | HANGUP),
            "data and last writer hangup coexist");
    require(call(63, fds[0], (long)&byte, 1, 0) == 1 && byte == 'x', "drain pipe tail");
    require(poll_entries(test, 1, &now) == 1 && test[0].revents == HANGUP
            && call(63, fds[0], (long)&byte, 1, 0) == 0, "HUP with real EOF");
    test[0].events = 0;
    require(poll_entries(test, 1, &now) == 1 && test[0].revents == HANGUP,
            "hangup without request");
    close(fds[0]);
}

static void test_pipe_poll_wait(long me, long parent)
{
    int fds[2];
    empty_pipe(fds);
    struct poll_entry probe = {fds[0], READABLE, 99};
    struct timespec timeout = {0, 20000000L};
    long start = clock_ns(1);
    require(poll_entries(&probe, 1, &timeout) == 0 && !probe.revents
            && !timeout.sec && !timeout.nsec && clock_ns(1) - start >= 20000000L,
            "live empty pipe sleeps until deadline");
    close(fds[0]);
    close(fds[1]);

    long before = signal_count;
    for (int mode = 0; mode < 3; ++mode) {
        empty_pipe(fds);
        long child = fork();
        if (!child) {
            close(fds[0]);
            close(await_state(me, parent, 'S'));
            if (mode == 0)
                require(call(64, fds[1], (long)"w", 1, 0) == 1, "wake reader with data");
            if (mode == 2)
                require(call(129, me, 2, 0, 0) == 0, "interrupt pipe poll");
            close(fds[1]);
            end(0);
        }
        // Retain a writer for the signal case to rule out an EOF wake.
        if (mode != 2)
            close(fds[1]);
        probe = (struct poll_entry){fds[0], READABLE, 99};
        timeout = (struct timespec){3, 0};
        long result = poll_entries(&probe, 1, &timeout);
        char byte = 0;
        if (mode == 0) {
            require(result == 1 && (probe.revents & READABLE)
                    && call(63, fds[0], (long)&byte, 1, 0) == 1 && byte == 'w',
                    "parent wakes for data");
        } else if (mode == 1) {
            require(result == 1 && probe.revents == HANGUP
                    && call(63, fds[0], (long)&byte, 1, 0) == 0,
                    "parent wakes for last writer close");
        } else {
            require(result == -4 && probe.revents == 0 && signal_count == before + 1
                    && signal_sender == child && (timeout.sec > 0 || timeout.nsec > 0),
                    "caught signal interrupts no-data wait");
            close(fds[1]);
        }
        int status = -1;
        require(call(260, child, (long)&status, 0, 0) == child && status == 0, "poll peer reaped");
        close(fds[0]);
    }
    out("PIPE PPOLL READ WRITE HUP ERR TIMEOUT AND SIGNAL OK\n");
}

struct select_mask {
    const unsigned long *set;
    unsigned long size;
};

static long select_sets(long nfds, unsigned long *readers, unsigned long *writers,
                        unsigned long *exceptions, struct timespec *timeout,
                        const struct select_mask *mask)
{
    return call6(72, nfds, (long)readers, (long)writers, (long)exceptions,
                 (long)timeout, (long)mask);
}

static void test_pselect_sets(void)
{
    int fds[2];
    empty_pipe(fds);
    const unsigned long read_bit = 1UL << fds[0], write_bit = 1UL << fds[1];
    struct timespec zero = {0, 0};
    unsigned long readers[2] = {read_bit | (1UL << 63), 0xfeedUL};
    unsigned long writers[2] = {write_bit, 0xfeedUL};
    unsigned long exceptions = read_bit;
    require(select_sets(fds[1] + 1, readers, writers, &exceptions, &zero, 0) == 1
            && readers[0] == 0 && writers[0] == write_bit && exceptions == 0
            && readers[1] == 0xfeedUL && writers[1] == 0xfeedUL,
            "fd_set filtering and whole-word copy bound");
    readers[0] = read_bit;
    struct timespec timeout = {0, 20000000L};
    long start = clock_ns(1);
    require(select_sets(fds[0] + 1, readers, 0, 0, &timeout, 0) == 0
            && readers[0] == 0 && !timeout.sec && !timeout.nsec
            && clock_ns(1) - start >= 20000000L, "empty pipe clears set at deadline");

    long high = call(25, fds[0], 0, 70, 0);
    require(high >= 70 && high < 128, "high pipe descriptor");
    require(call(64, fds[1], (long)"h", 1, 0) == 1, "ready high pipe");
    readers[0] = 0;
    readers[1] = 1UL << (high - 64);
    require(select_sets(high + 1, readers, 0, 0, &zero, 0) == 1
            && readers[1] == (1UL << (high - 64)), "second ABI word");
    close(high);
    require(select_sets(high + 1, readers, 0, 0, &zero, 0) == -9
            && readers[1] == (1UL << (high - 64)), "closed selected fd EBADF without copyout");
    require(select_sets(high, readers, 0, 0, &zero, 0) == 0 && readers[1] == 0,
            "ignore closed selected fd at or above nfds");
    readers[1] = 1UL << (high - 64);
    require(select_sets(128, readers, 0, 0, &zero, 0) == -9
            && readers[1] == (1UL << (high - 64)), "full 128-fd scan catches closed bit");
    long very_high = call(25, fds[0], 0, 200, 0);
    require(very_high >= 200 && very_high < 256, "fourth-word pipe descriptor");
    unsigned long wide_readers[4] = {0, 0, 0, 1UL << (very_high - 192)};
    require(select_sets(very_high + 1, wide_readers, 0, 0, &zero, 0) == 1
            && wide_readers[3] == (1UL << (very_high - 192)), "fourth ABI word ready");
    close(very_high);
    require(select_sets(256, wide_readers, 0, 0, &zero, 0) == -9
            && wide_readers[3] == (1UL << (very_high - 192)), "full 256-fd scan catches closed bit");
    close(fds[0]);
    close(fds[1]);

    const char *path = "/tmp/pselect_probe_file";
    long fd = call(56, -100, (long)path, 0x42, 0600);
    require(fd >= 0 && fd < 64, "regular file for select");
    readers[0] = writers[0] = exceptions = 1UL << fd;
    require(select_sets(fd + 1, readers, writers, &exceptions, &zero, 0) == 2
            && readers[0] == (1UL << fd) && writers[0] == readers[0] && exceptions == 0,
            "count the same descriptor in both output sets");
    close(fd);
    require(call(35, -100, (long)path, 0, 0) == 0, "remove select temporary file");

    const unsigned long empty = 0;
    const struct select_mask malformed = {&empty, 9};
    const struct select_mask absent = {0, 9};
    struct timespec neg_sec = {-1, 0};
    struct timespec bad_nsec = {0, 1000000000L};
    require(select_sets(-1, 0, 0, 0, &zero, 0) == -22, "negative nfds");
    require(select_sets(1, (unsigned long *)1, 0, 0, &zero, 0) == -14, "bad fd_set");
    require(select_sets(0, 0, 0, 0, (struct timespec *)1, 0) == -14, "bad timespec");
    require(select_sets(128, 0, 0, 0, &neg_sec, 0) == -22, "negative timeout seconds");
    require(select_sets(0, 0, 0, 0, &bad_nsec, 0) == -22, "out-of-range timeout nanoseconds");
    require(select_sets(0, 0, 0, 0, &zero, (const struct select_mask *)1) == -14,
            "bad sigset argument pack");
    require(select_sets(0, 0, 0, 0, &zero, &malformed) == -22, "bad sigset size");
    require(select_sets(0, (unsigned long *)1, 0, 0, &zero, &absent) == 0,
            "ignore empty sets and null sigset pointer");

    empty_pipe(fds);
    long ro_page = call6(222, 0, 4096, 1, 0x22, -1, 0);
    require(ro_page > 0, "map read-only fd_set page");
    writers[0] = 1UL << fds[1];
    require(select_sets(0, (unsigned long *)ro_page, 0, 0, &zero, 0) == 0,
            "nfds zero ignores read-only fd_set");
    require(select_sets(fds[1] + 1, (unsigned long *)ro_page, writers, 0, &zero, 0) == -14
            && writers[0] == (1UL << fds[1]),
            "read-only input set fails before writing ready output");
    require(call(215, ro_page, 4096, 0, 0) == 0, "unmap read-only fd_set page");
    close(fds[0]);
    close(fds[1]);
}

static void test_pselect_wait(long me, long parent)
{
    int fds[2];
    empty_pipe(fds);
    long child = fork();
    if (!child) {
        close(fds[0]);
        close(await_state(me, parent, 'S'));
        require(call(64, fds[1], (long)"s", 1, 0) == 1, "write for select waiter");
        close(fds[1]);
        end(0);
    }
    close(fds[1]);
    const unsigned long read_bit = 1UL << fds[0];
    unsigned long readers = read_bit, exceptions = read_bit;
    struct timespec timeout = {2, 0};
    require(select_sets(fds[0] + 1, &readers, 0, &exceptions, &timeout, 0) == 1
            && readers == read_bit && exceptions == 0, "pipe reader wakes as readable");
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "select writer reaped");
    char byte;
    require(call(63, fds[0], (long)&byte, 1, 0) == 1 && byte == 's', "read select payload");
    readers = exceptions = read_bit;
    timeout = (struct timespec){0, 0};
    require(select_sets(fds[0] + 1, &readers, 0, &exceptions, &timeout, 0) == 1
            && readers == read_bit && exceptions == 0
            && call(63, fds[0], (long)&byte, 1, 0) == 0, "EOF readable, not exceptional");
    close(fds[0]);

    empty_pipe(fds);
    const unsigned long before = signal_count, int_bit = 1UL << 1, empty = 0;
    const struct select_mask temporary = {&empty, 8};
    require(call(135, 0, (long)&int_bit, 0, 8) == 0, "block INT before selecting");
    child = fork();
    if (!child) {
        close(await_state(me, parent, 'S'));
        require(call(129, me, 2, 0, 0) == 0, "interrupt select");
        end(0);
    }
    readers = 1UL << fds[0];
    exceptions = readers;
    timeout = (struct timespec){2, 0};
    require(select_sets(fds[0] + 1, &readers, 0, &exceptions, &timeout, &temporary) == -4
            && readers == (1UL << fds[0]) && exceptions == readers
            && (timeout.sec > 0 || timeout.nsec > 0) && signal_count == before + 1
            && signal_sender == child, "signal interruption preserves fd_set input");
    unsigned long mask = 0;
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == int_bit, "select original mask restored");
    require(call(135, 1, (long)&int_bit, 0, 8) == 0, "unblock after select");
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "select sender reaped");
    close(fds[0]);
    close(fds[1]);
    out("PSELECT SETS EOF TIMEOUT AND SIGNAL MASK OK\n");
}

static void test_pipe_fcntl_ioctl(long me)
{
    int fds[2];
    empty_pipe(fds);

    long cap = call(25, fds[0], 1032, 0, 0);
    require(cap == 65536 && call(25, fds[1], 1032, 0, 0) == cap
            && call(25, fds[0], 0x100000408L, 0, 0) == cap,
            "F_GETPIPE_SZ on both pipe ends");
    require(call(25, fds[1], 1031, 8192, 0) == 8192
            && call(25, fds[1], 1032, 0, 0) == 8192
            && call(25, fds[1], 1031, 65536, 0) == 65536,
            "F_SETPIPE_SZ resizes pipe capacity");
    require(call(25, -1, 1032, 0, 0) == -9 && call(25, -1, 1031, 4096, 0) == -9,
            "pipe fcntl badfd EBADF");
    require(call(25, 1, 1032, 0, 0) == -9, "stdout F_GETPIPE_SZ EBADF");

    long proc_fd = open_stat(me, 0);
    require(proc_fd >= 0 && call(25, proc_fd, 1032, 0, 0) == -9,
            "proc file F_GETPIPE_SZ EBADF");
    close(proc_fd);
    const char *path = "/tmp/pipe_query_probe_file";
    long reg = call(56, -100, (long)path, 0x42, 0600);
    require(reg >= 0 && call(25, reg, 1032, 0, 0) == -9,
            "regular file F_GETPIPE_SZ EBADF");
    long dir = call(56, -100, (long)"/tmp", 0x10000, 0);
    require(dir >= 0 && call(25, dir, 1032, 0, 0) == -9,
            "directory F_GETPIPE_SZ EBADF");

    int unread = -1;
    require(call(29, fds[0], 0x541B, (long)&unread, 0) == 0 && unread == 0,
            "empty pipe FIONREAD read end");
    unread = -1;
    require(call(29, fds[1], 0x10000541BL, (long)&unread, 0) == 0 && unread == 0,
            "empty pipe FIONREAD write end");

    require(call(29, -1, 0x541B, 1, 0) == -9, "ioctl FIONREAD badfd before EFAULT");
    require(call(29, fds[0], 0x5413, 1, 0) == -25, "unsupported pipe ioctl ENOTTY before EFAULT");
    require(call(29, 1, 0x541B, (long)&unread, 0) == -25, "stdout FIONREAD ENOTTY");
    require(call(29, reg, 0x541B, (long)&unread, 0) == -25, "regular file FIONREAD ENOTTY");
    require(call(29, dir, 0x541B, (long)&unread, 0) == -25, "directory FIONREAD ENOTTY");
    close(reg);
    close(dir);
    require(call(35, -100, (long)path, 0, 0) == 0, "unlink pipe probe temporary file");

    require(call(29, fds[0], 0x541B, 0, 0) == -14 && call(29, fds[1], 0x541B, 1, 0) == -14,
            "pipe FIONREAD bad user pointer EFAULT");
    long ro_page = call6(222, 0, 4096, 1, 0x22, -1, 0);
    require(ro_page > 0, "map read-only ioctl arg page");
    require(call(29, fds[0], 0x541B, ro_page, 0) == -14,
            "pipe FIONREAD read-only user pointer EFAULT");
    require(call(215, ro_page, 4096, 0, 0) == 0, "unmap read-only ioctl arg page");

    static char payload[4097];
    static char sink[4096];
    for (long i = 0; i < (long)sizeof(payload); ++i) {
        payload[i] = (char)('a' + (i % 23));
    }
    require(call(64, fds[1], (long)payload, 100, 0) == 100, "pipe seed write");
    unread = -1;
    require(call(29, fds[0], 0x541B, (long)&unread, 0) == 0 && unread == 100,
            "pipe FIONREAD read end after write");
    unread = -1;
    require(call(29, fds[1], 0x541B, (long)&unread, 0) == 0 && unread == 100,
            "pipe FIONREAD write end after write");
    require(call(63, fds[0], (long)sink, 40, 0) == 40, "pipe partial drain");
    unread = -1;
    require(call(29, fds[0], 0x541B, (long)&unread, 0) == 0 && unread == 60,
            "pipe FIONREAD after partial read");

    long dup_w = call(23, fds[1], 0, 0, 0);
    require(dup_w >= 0 && call(25, dup_w, 1032, 0, 0) == cap, "dup pipe F_GETPIPE_SZ");
    unread = -1;
    require(call(29, dup_w, 0x541B, (long)&unread, 0) == 0 && unread == 60,
            "dup pipe FIONREAD");

    require(call(25, fds[1], 4, 0x800, 0) == 0, "set O_NONBLOCK on pipe write end");
    for (long fill = 60; fill + 4096 < cap; fill += 4096) {
        require(call(64, fds[1], (long)payload, 4096, 0) == 4096, "fill pipe to < PIPE_BUF free");
    }
    long occ = cap - 4036;
    require(call(64, fds[1], (long)payload, 4096, 0) == -11,
            "atomic PIPE_BUF write EAGAIN when less free space remains");
    unread = -1;
    require(call(29, fds[1], 0x541B, (long)&unread, 0) == 0 && unread == occ,
            "pipe occupancy unchanged after atomic EAGAIN");
    require(call(64, fds[1], (long)payload, 4097, 0) == cap - occ,
            "non-atomic oversized write fills remaining pipe capacity");
    unread = -1;
    require(call(29, dup_w, 0x541B, (long)&unread, 0) == 0 && unread == cap,
            "full pipe FIONREAD matches capacity");
    require(call(64, fds[1], (long)payload, 1, 0) == -11, "write to full nonblock pipe EAGAIN");

    close(fds[1]);
    close(dup_w);
    require(call(63, fds[0], (long)sink, 1000, 0) == 1000, "drain after writers closed");
    unread = -1;
    require(call(29, fds[0], 0x541B, (long)&unread, 0) == 0 && unread == cap - 1000,
            "FIONREAD tracks remaining buffered bytes after EOF");
    for (long i = 0; i < 60; ++i) {
        require(sink[i] == (char)('a' + ((40 + i) % 23)), "first tail bytes match");
    }
    for (long i = 60; i < 1000; ++i) {
        require(sink[i] == (char)('a' + ((i - 60) % 23)), "wrapped prefix bytes match");
    }
    long drained = 0;
    while (drained < cap - 1000) {
        long want = cap - 1000 - drained;
        if (want > (long)sizeof(sink)) want = (long)sizeof(sink);
        long n = call(63, fds[0], (long)sink, want, 0);
        require(n == want, "drain remaining wrapped bytes");
        for (long j = 0; j < n; ++j) {
            long off = (940 + drained + j) % 4096;
            require(sink[j] == (char)('a' + (off % 23)), "wrapped tail bytes match");
        }
        drained += n;
    }
    unread = -1;
    require(call(29, fds[0], 0x541B, (long)&unread, 0) == 0 && unread == 0,
            "FIONREAD zero at pipe EOF");
    require(call(63, fds[0], (long)sink, 1, 0) == 0, "pipe EOF after drain");
    close(fds[0]);
    out("PIPE F_GETPIPE_SZ AND FIONREAD OK\n");
}

static volatile long sigpipe_hits, sigpipe_sender;

static void catch_pipe(int signal, const int *info, unsigned char *ucontext)
{
    require(signal == 13 && info[0] == 13 && info[2] == 0 && info[5] == 0,
            "SIGPIPE siginfo");
    require((const unsigned char *)info + 128 == ucontext && !((long)info & 15),
            "sigpipe siginfo and ucontext alignment");
    long mask = 0;
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == (1L << (13 - 1)),
            "sigpipe handler mask");
    sigpipe_sender = info[4];
    ++sigpipe_hits;
}

static void test_caught_sigpipe(long me)
{
    const long sigpipe = 13;
    const long pipe_bit = 1L << (sigpipe - 1);
    const long action[3] = {(long)catch_pipe, 0x10000004, 0};
    sigpipe_hits = 0;
    sigpipe_sender = -1;
    require(call(134, sigpipe, (long)action, 0, 8) == 0, "register caught SIGPIPE");

    int fds[2];
    require(call(59, (long)fds, 0, 0, 0) == 0, "sigpipe test pipe");
    close(fds[0]);

    require(call(64, fds[1], (long)"p", 1, 0) == -32, "caught SIGPIPE write EPIPE");
    require(sigpipe_hits == 1 && sigpipe_sender == 0, "caught SIGPIPE broken pipe delivered");

    require(call(135, 0, (long)&pipe_bit, 0, 8) == 0, "block SIGPIPE");
    require(call(64, fds[1], (long)"p", 1, 0) == -32, "blocked SIGPIPE write EPIPE");
    require(sigpipe_hits == 1, "blocked SIGPIPE deferred");
    require(call(135, 1, (long)&pipe_bit, 0, 8) == 0, "unblock SIGPIPE");
    long mask = -1;
    require(call(135, 0, 0, (long)&mask, 8) == 0 && mask == 0, "mask restored after deferred SIGPIPE");
    require(sigpipe_hits == 2 && sigpipe_sender == 0, "deferred SIGPIPE delivered on unblock");

    require(call(129, me, sigpipe, 0, 0) == 0, "self kill SIGPIPE");
    require(sigpipe_hits == 3 && sigpipe_sender == me, "self SIGPIPE sender recorded");

    set_action(sigpipe, 1);
    require(call(64, fds[1], (long)"p", 1, 0) == -32, "ignored SIGPIPE write EPIPE");
    require(sigpipe_hits == 3, "ignored SIGPIPE skips handler");

    set_action(sigpipe, 0);
    long child = fork();
    if (child == 0) {
        call(64, fds[1], (long)"p", 1, 0);
        require(0, "default SIGPIPE child returned");
    }
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == sigpipe,
            "default SIGPIPE child wait status");
    close(fds[1]);
    out("CAUGHT SIGPIPE WRITE BLOCK UNBLOCK IGN AND DFL OK\n");
}

static long requeue_waiter(long me, volatile unsigned int *word, int mask,
                           const struct timespec *deadline)
{
    long pid = fork();
    if (pid == 0) {
        int op = 9 | (deadline != 0 ? 256 : 0);
        long result = call6(98, (long)word, op, 0, (long)deadline, 0, mask);
        require(result == (deadline != 0 ? -110 : 0), "requeue waiter result");
        end(0);
    }
    close(await_state(pid, me, 'S'));
    return pid;
}

static void test_futex_requeue(long me, volatile unsigned int *source,
                               volatile unsigned int *target)
{
    long first = requeue_waiter(me, source, 1, 0);
    long second = requeue_waiter(me, source, 2, 0);
    long old_target = requeue_waiter(me, target, 2, 0);
    long expires = clock_ns(0) + 400000000L;
    struct timespec deadline = {expires / 1000000000L, expires % 1000000000L};
    long timed = requeue_waiter(me, source, 4, &deadline);

    require(call6(98, (long)source, 3, -1, 1, (long)target, 0) == -22,
            "requeue negative wake count");
    require(call6(98, (long)source, 3, 1, -1, (long)target, 0) == -22,
            "requeue negative move count");
    require(call6(98, (long)source, 3, 1, 1, (long)target + 1, 0) == -22,
            "requeue misaligned destination");
    require(call6(98, (long)source, 3, 1, 1, 0, 0) == -14,
            "requeue unmapped destination");
    require(call(260, first, 0, 1, 0) == 0, "requeue errors leave source parked");
    require(call6(98, (long)source, 3, 0, 0x7fffffff, (long)source, 0) == 3,
            "requeue same key counts each waiter once");

    require(call6(98, (long)source, 3, 1, 0x7fffffff, (long)target, 0) == 3,
            "requeue returns number woken and moved");
    int status = -1;
    require(call(260, first, (long)&status, 0, 0) == first && status == 0,
            "requeue wakes the first source waiter");
    require(call6(98, (long)source, 1, 0x7fffffff, 0, 0, 0) == 0,
            "requeue removed remaining source waiters");
    require(call6(98, (long)target, 10, 1, 0, 0, 1) == 0,
            "requeue preserves destination wake mask");
    require(call6(98, (long)target, 10, 1, 0, 0, 2) == 1,
            "wake first matching destination waiter");
    require(call(260, old_target, (long)&status, 0, 0) == old_target && status == 0,
            "requeue appends after existing destination waiter");
    require(call6(98, (long)target, 10, 1, 0, 0, 2) == 1,
            "wake moved matching waiter");
    require(call(260, second, (long)&status, 0, 0) == second && status == 0,
            "moved waiter resumes at destination");
    require(call(260, timed, (long)&status, 0, 0) == timed && status == 0
                && clock_ns(0) >= expires,
            "moved waiter retains realtime deadline");
    require(call6(98, (long)target, 1, 0x7fffffff, 0, 0, 0) == 0,
            "expired moved waiter leaves destination");
    out("FUTEX REQUEUE COUNTS FIFO BITSET AND DEADLINE OK\n");
}

static void test_futex_shared_and_errors(long me)
{
    volatile unsigned int priv_word __attribute__((aligned(4))) = 0;
    const struct timespec zero_ts = {0, 0};
    const struct timespec neg_sec = {-1, 0};
    const struct timespec bad_nsec = {0, 1000000000L};

    require(call6(98, (long)&priv_word, 5, 0, 0, 0, 0) == -38, "futex unsupported op ENOSYS");
    require(call6(98, (long)&priv_word, 256, 0, 0, 0, 0) == -38, "FUTEX_WAIT|CLOCK_REALTIME ENOSYS");
    require(call6(98, (long)&priv_word, 257, 1, 0, 0, 0) == -38, "FUTEX_WAKE|CLOCK_REALTIME ENOSYS");
    require(call6(98, (long)&priv_word, 266, 1, 0, 0, 1) == -38, "FUTEX_WAKE_BITSET|CLOCK_REALTIME ENOSYS");
    require(call6(98, (long)&priv_word, 9, 0, 0, 0, 0) == -22, "FUTEX_WAIT_BITSET zero val3 EINVAL");
    require(call6(98, (long)&priv_word, 10, 1, 0, 0, 0) == -22, "FUTEX_WAKE_BITSET zero val3 EINVAL");
    require(call6(98, 0, 0, 0, 0, 0, 0) == -14, "FUTEX_WAIT NULL uaddr EFAULT");
    long unmapped_page = call6(222, 0, 4096, 1, 0x22, -1, 0);
    require(unmapped_page > 0 && call(215, unmapped_page, 4096, 0, 0) == 0,
            "allocate and unmap probe address");
    require(call6(98, unmapped_page, 1, 1, 0, 0, 0) == -14, "FUTEX_WAKE unmapped uaddr EFAULT");
    require(call6(98, (long)((const char *)&priv_word + 1), 0, 0, 0, 0, 0) == -22,
            "FUTEX_WAIT unaligned uaddr EINVAL");
    require(call6(98, (long)((const char *)&priv_word + 2), 1, 1, 0, 0, 0) == -22,
            "FUTEX_WAKE unaligned uaddr EINVAL");
    require(call6(98, (long)&priv_word, 0, 1, 1, 0, 0) == -14,
            "FUTEX_WAIT bad timeout checked even when *uaddr != val");
    require(call6(98, (long)&priv_word, 0, 1, (long)&neg_sec, 0, 0) == -22,
            "FUTEX_WAIT negative timeout checked even when *uaddr != val");
    require(call6(98, (long)&priv_word, 0, 1, (long)&bad_nsec, 0, 0) == -22,
            "FUTEX_WAIT invalid nsec checked even when *uaddr != val");
    require(call6(98, (long)&priv_word, 0, 1, (long)&zero_ts, 0, 0) == -11,
            "FUTEX_WAIT EAGAIN when *uaddr != val");
    require(call6(98, (long)&priv_word, 0, 1, 0, 0, 0) == -11,
            "FUTEX_WAIT NULL timeout EAGAIN when *uaddr != val");
    require(call6(98, (long)&priv_word, 0, 0, (long)&zero_ts, 0, 0) == -110,
            "FUTEX_WAIT zero timeout ETIMEDOUT");
    require(call6(98, (long)&priv_word, 9, 0, (long)&zero_ts, 0, 1) == -110,
            "FUTEX_WAIT_BITSET past deadline ETIMEDOUT");
    require(call6(98, (long)&priv_word, 9 | 256, 0, (long)&zero_ts, 0, 1) == -110,
            "FUTEX_WAIT_BITSET|CLOCK_REALTIME past deadline ETIMEDOUT");
    const long second = 1000000000L;
    for (int realtime = 0; realtime <= 1; ++realtime) {
        long clock = realtime ? 0 : 1;
        long target = clock_ns(clock) + 20000000L;
        const struct timespec absolute = {target / second, target % second};
        require(call6(98, (long)&priv_word, 9 | (realtime ? 256 : 0), 0,
                      (long)&absolute, 0, 1) == -110 && clock_ns(clock) >= target,
                realtime ? "realtime futex deadline" : "monotonic futex deadline");
    }
    require(call6(98, (long)&priv_word, 1, -1, 0, 0, 0) == 0, "FUTEX_WAKE negative count");

    const char *path = "/tmp/futex_probe_file";
    static char zeros[4096];
    long fd = call(56, -100, (long)path, 0x42, 0600);
    require(fd >= 0, "open futex shared backing file");
    require(call(64, fd, (long)zeros, 4096, 0) == 4096, "seed futex shared backing file");
    long mapped = call6(222, 0, 4096, 3, 1, fd, 0);
    require(mapped > 0, "mmap MAP_SHARED futex page");
    volatile unsigned int *shared = (volatile unsigned int *)mapped;
    shared[0] = 0;
    shared[1] = 7;
    require(call6(98, (long)&shared[1], 0, 6, 0, 0, 0) == -11,
            "shared offset word mismatch EAGAIN");

    // Child 1: FUTEX_WAIT_PRIVATE must be isolated from shared wake and parent private wake.
    long child_priv = fork();
    if (child_priv == 0) {
        const struct timespec delay = {0, 100000000L};
        require(call6(98, (long)&shared[0], 128, 0, (long)&delay, 0, 0) == -110,
                "FUTEX_WAIT_PRIVATE timeout");
        end(0);
    }
    close(await_state(child_priv, me, 'S'));
    require(call6(98, (long)&shared[0], 1, 1, 0, 0, 0) == 0,
            "shared wake skips private waiter");
    require(call6(98, (long)&shared[0], 1 | 128, 1, 0, 0, 0) == 0,
            "parent private wake skips child private waiter");
    int status = -1;
    require(call(260, child_priv, (long)&status, 0, 0) == child_priv && status == 0,
            "private waiter timed out and reaped");

    // Children 2 & 3: MAP_SHARED FUTEX_WAIT preserves FIFO order while *uaddr remains 0.
    long child_fifo1 = fork();
    if (child_fifo1 == 0) {
        require(call6(98, (long)&shared[0], 0, 0, 0, 0, 0) == 0, "shared fifo waiter 1 woken");
        require(shared[0] == 0, "checkpoint word unchanged across wake");
        end(11);
    }
    close(await_state(child_fifo1, me, 'S'));
    long child_fifo2 = fork();
    if (child_fifo2 == 0) {
        require(call6(98, (long)&shared[0], 0, 0, 0, 0, 0) == 0, "shared fifo waiter 2 woken");
        end(22);
    }
    close(await_state(child_fifo2, me, 'S'));
    require(call6(98, (long)&shared[1], 1, 0x7fffffff, 0, 0, 0) == 0,
            "wake on distinct offset in same shared page skips shared[0]");
    require(call6(98, (long)&shared[0], 1, 1, 0, 0, 0) == 1, "wake single FIFO shared waiter");
    require(call(260, child_fifo1, (long)&status, 0, 0) == child_fifo1 && status == (11 << 8),
            "first queued shared waiter woke first");
    require(call(260, child_fifo2, 0, 1, 0) == 0, "second FIFO waiter remains parked");
    require(call6(98, (long)&shared[0], 1, 0x7fffffff, 0, 0, 0) == 1,
            "wake remaining shared waiter with INT_MAX");
    require(call(260, child_fifo2, (long)&status, 0, 0) == child_fifo2 && status == (22 << 8),
            "second FIFO waiter reaped");

    // Children 4 & 5: FUTEX_WAIT_BITSET / FUTEX_WAKE_BITSET selective wakeup.
    long child_bit1 = fork();
    if (child_bit1 == 0) {
        require(call6(98, (long)&shared[0], 9, 0, 0, 0, 0x1) == 0, "bitset 0x1 woken");
        end(31);
    }
    close(await_state(child_bit1, me, 'S'));
    long child_bit2 = fork();
    if (child_bit2 == 0) {
        require(call6(98, (long)&shared[0], 9, 0, 0, 0, 0x2) == 0, "bitset 0x2 woken");
        end(32);
    }
    close(await_state(child_bit2, me, 'S'));
    require(call6(98, (long)&shared[0], 10, 0x7fffffff, 0, 0, 0x4) == 0,
            "bitset 0x4 wakes no non-matching waiters");
    require(call6(98, (long)&shared[0], 10, 0x7fffffff, 0, 0, 0x2) == 1,
            "bitset 0x2 wakes matching waiter");
    require(call(260, child_bit2, (long)&status, 0, 0) == child_bit2 && status == (32 << 8),
            "bitset 0x2 waiter reaped");
    require(call(260, child_bit1, 0, 1, 0) == 0, "bitset 0x1 waiter still parked");
    require(call6(98, (long)&shared[0], 10, 1, 0, 0, 0x3) == 1,
            "bitset 0x3 wakes remaining 0x1 waiter");
    require(call(260, child_bit1, (long)&status, 0, 0) == child_bit1 && status == (31 << 8),
            "bitset 0x1 waiter reaped");

    // Child 6: caught signal interrupts FUTEX_WAIT with -EINTR even under SA_RESTART.
    long child_sig = fork();
    if (child_sig == 0) {
        const long action[3] = {(long)catch_pipe, 0x10000004, 0};
        sigpipe_hits = 0;
        sigpipe_sender = -1;
        require(call(134, 13, (long)action, 0, 8) == 0, "child register SIGPIPE");
        require(call6(98, (long)&shared[0], 0, 0, 0, 0, 0) == -4,
                "caught SIGPIPE interrupts FUTEX_WAIT with EINTR");
        require(sigpipe_hits == 1 && sigpipe_sender == me, "futex EINTR handler ran");
        end(0);
    }
    close(await_state(child_sig, me, 'S'));
    require(call(129, child_sig, 13, 0, 0) == 0, "send SIGPIPE to futex waiter");
    require(call(260, child_sig, (long)&status, 0, 0) == child_sig && status == 0,
            "signal-interrupted futex waiter reaped");

    test_futex_requeue(me, &shared[2], &shared[3]);
    require(call(215, mapped, 4096, 0, 0) == 0, "munmap futex page");
    close(fd);
    require(call(35, -100, (long)path, 0, 0) == 0, "unlink futex probe backing file");
    out("FUTEX SHARED PRIVATE BITSET TIMEOUT EINTR AND ERRORS OK\n");
}

static void test_shared_anon_mmap_and_futex(long me)
{
    require(call6(222, 0, 0, 3, 0x21, -1, 0) == -22, "shared anon zero length EINVAL");
    require(call6(222, 0, 4096, 3, 0x21, -1, 1) == -22, "shared anon unaligned offset EINVAL");
    require(call6(222, 0, 4096, 8, 0x21, -1, 0) == -22, "shared anon invalid prot EINVAL");
    require(call6(222, 0, 4096, 3, 0x23, -1, 0) == -95,
            "MAP_SHARED_VALIDATE | MAP_ANONYMOUS EOPNOTSUPP");

    long map_addr = call6(222, 0, 8192, 3, 0x21, -1, 0);
    require(map_addr > 0 && (map_addr & 4095) == 0, "mmap MAP_SHARED|MAP_ANONYMOUS");
    long ctrl_addr = call6(222, 0, 4096, 3, 0x22, -1, 0);
    require(ctrl_addr > 0 && (ctrl_addr & 4095) == 0, "mmap MAP_PRIVATE control page");
    volatile unsigned int *shmem = (volatile unsigned int *)map_addr;
    volatile unsigned int *ctrl = (volatile unsigned int *)ctrl_addr;
    require(shmem[0] == 0 && shmem[1] == 0 && shmem[1024] == 0 && ctrl[0] == 0,
            "shared anon pages zero-initialized");

    shmem[0] = 0x11223344U;
    shmem[1] = 0U;
    shmem[2] = 0U;
    shmem[3] = 0U;
    shmem[1024] = 0x55667788U;
    ctrl[0] = 0x55U;

    require(call(227, map_addr, 8192, 4, 0) == 0, "msync shared anon region");
    require(call(226, map_addr + 4096, 4096, 0, 0) == 0, "mprotect shared anon PROT_NONE");
    require(call(226, map_addr + 4096, 4096, 3, 0) == 0, "mprotect shared anon restore RW");
    require(shmem[1024] == 0x55667788U, "shared anon retained contents across PROT_NONE");

    long child_sync = fork();
    if (child_sync == 0) {
        require(shmem[0] == 0x11223344U && shmem[1024] == 0x55667788U && ctrl[0] == 0x55U,
                "child inherited shared anon and private pages");
        shmem[2] = 0xCAFEBABEU;
        ctrl[0] = 0x99U;
        require(call(226, map_addr + 4096, 4096, 1, 0) == 0, "child mprotect page2 PROT_READ");
        require(call6(98, (long)&shmem[1], 0, 0, 0, 0, 0) == 0,
                "child shared anon FUTEX_WAIT woken");
        require(shmem[1] == 1U && shmem[1024] == 0x99AABBCCU,
                "parent writes visible to child after fork");
        require(call(215, map_addr, 8192, 0, 0) == 0, "child munmap shared anon");
        end(41);
    }
    close(await_state(child_sync, me, 'S'));
    require(shmem[2] == 0xCAFEBABEU && ctrl[0] == 0x55U,
            "child shared anon write visible, private control isolated");
    shmem[1] = 1U;
    shmem[1024] = 0x99AABBCCU;
    require(call6(98, (long)&shmem[1], 1, 1, 0, 0, 0) == 1,
            "parent shared anon FUTEX_WAKE wakes child");
    int status = -1;
    require(call(260, child_sync, (long)&status, 0, 0) == child_sync && status == (41 << 8),
            "shared anon futex child reaped");
    require(shmem[1] == 1U && shmem[2] == 0xCAFEBABEU,
            "parent retains shared anon mapping after child munmap and exit");

    long child_bit = fork();
    if (child_bit == 0) {
        require(call6(98, (long)&shmem[3], 9, 0, 0, 0, 0x4) == 0,
                "child shared anon FUTEX_WAIT_BITSET woken");
        end(42);
    }
    close(await_state(child_bit, me, 'S'));
    require(call6(98, (long)&shmem[3], 10, 1, 0, 0, 0x2) == 0,
            "shared anon bitset non-matching wake returns 0");
    require(call6(98, (long)&shmem[3], 10, 1, 0, 0, 0x4) == 1,
            "shared anon bitset matching wake returns 1");
    require(call(260, child_bit, (long)&status, 0, 0) == child_bit && status == (42 << 8),
            "shared anon bitset child reaped");

    require(call(215, map_addr, 4096, 0, 0) == 0, "partial munmap shared anon page 1");
    require(call(227, map_addr, 8192, 4, 0) == -12, "msync after partial unmap ENOMEM");
    require(shmem[1024] == 0x99AABBCCU, "page 2 intact after page 1 partial unmap");
    require(call(215, map_addr + 4096, 4096, 0, 0) == 0, "munmap shared anon page 2");
    require(call(215, ctrl_addr, 4096, 0, 0) == 0, "munmap private control page");
    out("SHARED ANON MMAP FORK MPROTECT AND FUTEX OK\n");
}

static unsigned int abi_u32(const unsigned char *bytes)
{
    return (unsigned int)bytes[0] | (unsigned int)bytes[1] << 8
        | (unsigned int)bytes[2] << 16 | (unsigned int)bytes[3] << 24;
}

static void test_memory_devices(void)
{
    const char *null_path = "/dev/./null";
    const char *zero_path = "/dev/zero";
    long null = call(56, -100, (long)null_path, 0x202, 0);
    long zero = call(56, -100, (long)zero_path, 2, 0);
    require(null >= 0 && zero >= 0, "open null with trunc and zero read-write");
    unsigned char stat[128], statx[256];
    require(call(79, -100, (long)null_path, (long)stat, 0) == 0
                && abi_u32(stat + 16) == 0020666 && abi_u32(stat + 32) == 0x103,
            "stat null char device major 1 minor 3");
    require(call(80, zero, (long)stat, 0, 0) == 0
                && abi_u32(stat + 16) == 0020666 && abi_u32(stat + 32) == 0x105
                && abi_u32(stat + 48) == 0,
            "fstat zero char device major 1 minor 5 and zero size");
    require(call6(291, -100, (long)zero_path, 0, 0x7ff, (long)statx, 0) == 0
                && abi_u32(statx + 0x80) == 1 && abi_u32(statx + 0x84) == 5,
            "statx zero rdev fields");

    long region = call6(222, 0, 8192, 3, 0x22, -1, 0);
    require(region > 0, "map two device buffer pages");
    unsigned char *buffer = (unsigned char *)region;
    for (int i = 0; i < 32; ++i) buffer[i] = 0x5a;
    require(call(226, region + 4096, 4096, 0, 0) == 0, "guard page for device I/O");
    require(call(63, null, region, 8, 0) == 0 && buffer[0] == 0x5a,
            "read null EOF leaves bytes intact");
    require(call(63, null, region + 4096, 8, 0) == 0, "read null touches no page");
    require(call(64, null, region + 4096, 8, 0) == 8, "write null discards inaccessible payload");
    require(call(68, zero, region + 4096, 8, 42) == 8, "positioned write zero discards payload");

    long iov[4] = {region + 2, 2, region + 6, 2};
    require(call(65, zero, (long)iov, 2, 0) == 4
                && buffer[2] == 0 && buffer[3] == 0 && buffer[6] == 0 && buffer[7] == 0
                && buffer[1] == 0x5a && buffer[4] == 0x5a,
            "readv zero scatters exact bytes");
    buffer[8] = buffer[9] = 0x5a;
    require(call(67, zero, region + 8, 2, 999) == 2 && buffer[8] == 0 && buffer[9] == 0,
            "pread zero ignores offset and reports supplied bytes");
    iov[0] = region + 4096;
    require(call(66, zero, (long)iov, 2, 0) == 4, "writev zero discards every vector");
    require(call(63, zero, region + 4096, 1, 0) == -14, "read zero fails on first bad byte");
    buffer[4092] = buffer[4095] = 0x5a;
    require(call(63, zero, region + 4092, 12, 0) == 4
                && buffer[4092] == 0 && buffer[4095] == 0,
            "read zero returns prefix before fault");
    require(call(62, zero, -1, 4, 0) == 0 && call(62, null, 0, 1, 0) == 0
                && call(62, zero, 0, 5, 0) == -22,
            "memory device seek resets position");
    require(call(46, zero, 0, 0, 0) == -22, "ftruncate rejects memory device");
    require(call(35, -100, (long)null_path, 0, 0) == -30, "built-in node cannot be removed");
    long readonly = call(56, -100, (long)zero_path, 0, 0);
    require(readonly >= 0 && call(64, readonly, region, 1, 0) == -9,
            "memory device still respects descriptor access mode");
    close(readonly);
    require(call(215, region, 8192, 0, 0) == 0, "unmap device buffers");
    close(zero);
    close(null);
    out("NULL ZERO CHAR STAT AND DEVICE IO OK\n");
}

static void test_dev_shm(void)
{
    const char *path = "/dev/shm/posix-shm-probe";
    /* O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK | O_RDWR | O_CREAT */
    long fd = call(56, -100, (long)path, 0xa0842, 0600);
    require(fd >= 0, "create named memory file under /dev/shm");
    require(call(46, fd, 4096, 0, 0) == 0, "size named memory file");
    long addr = call6(222, 0, 4096, 3, 1, fd, 0);
    require(addr > 0, "MAP_SHARED named memory file");
    volatile unsigned char *view = (volatile unsigned char *)addr;
    *view = 0xa5;
    unsigned char readback = 0;
    require(call(67, fd, (long)&readback, 1, 0) == 1 && readback == 0xa5,
            "named memory mapping shares descriptor backing");
    require(call(35, -100, (long)path, 0, 0) == 0, "unlink open named memory");
    require(call(56, -100, (long)path, 0, 0) == -2, "unlinked name no longer resolves");
    close(fd);
    require(*view == 0xa5, "unlinked named memory survives via mapping lease");
    require(call(215, addr, 4096, 0, 0) == 0, "unmap unlinked named memory");
    out("DEV SHM CREATE MAP UNLINK OK\n");
}


struct socket_address {
    unsigned short family;
    unsigned short port;
    unsigned int addr;
    unsigned char unused[8];
};

static void test_loopback_sockets(void)
{
    struct socket_address addr = {2, 0, 0, {0}}, peer = {0};
    long s = call(198, 2, 2, 17, 0);
    long c = call(198, 2, 2, 0, 0);
    require(s >= 0 && c >= 0, "UDP endpoints");
    require(call(200, s, (long)&addr, 16, 0) == 0, "UDP wildcard bind");
    unsigned int len = sizeof(addr);
    require(call(204, s, (long)&addr, (long)&len, 0) == 0 && addr.port != 0 && len == 16,
            "UDP auto port and getsockname");
    require(call(200, c, (long)&addr, 16, 0) == -98, "UDP duplicate bind rejected");
    addr.addr = 0x0100007f;
    char buf[8] = {0};
    require(call6(207, s, (long)buf, 8, 0x40, 0, 0) == -11, "UDP nonblocking receive");
    require(call6(206, c, (long)"abc", 3, 0, (long)&addr, 16) == 3, "UDP deliver datagram");
    require(call6(207, s, 1, 2, 0, 0, 0) == -14, "UDP failed copyout keeps datagram");
    len = sizeof(peer);
    require(call6(207, s, (long)buf, 2, 0, (long)&peer, (long)&len) == 2
                && buf[0] == 'a' && buf[1] == 'b' && peer.port != 0 && peer.addr == addr.addr,
            "UDP truncation and sender address");
    long timeout[2] = {0, 20000};
    require(call6(208, s, 1, 20, (long)timeout, sizeof(timeout), 0) == 0, "UDP receive timeout");
    long start = clock_ns(1);
    require(call6(207, s, (long)buf, 8, 0, 0, 0) == -11 && clock_ns(1) - start >= 20000000,
            "empty UDP receive times out with no packet remainder");
    close(c);
    close(s);

    addr.port = 0;
    addr.addr = 0;
    s = call(198, 2, 1 | 0x80000, 6, 0);
    c = call(198, 2, 1 | 0x800, 6, 0);
    require(s >= 0 && c >= 0, "TCP endpoints");
    require(call(25, s, 1, 0, 0) == 1 && (call(25, c, 3, 0, 0) & 0x800),
            "socket CLOEXEC and O_NONBLOCK");
    require(call(200, s, (long)&addr, 16, 0) == 0 && call(201, s, 1, 0, 0) == 0,
            "TCP bind and listen");
    len = sizeof(addr);
    require(call(204, s, (long)&addr, (long)&len, 0) == 0, "TCP listen address");
    addr.addr = 0x0100007f;
    require(call(203, c, (long)&addr, 16, 0) == 0, "TCP loopback connect");
    len = sizeof(peer);
    long accepted = call(202, s, (long)&peer, (long)&len, 0);
    require(accepted >= 0 && peer.addr == addr.addr && peer.port != 0 && len == 16,
            "TCP accept peer address");
    require(call(64, c, (long)"xy", 2, 0) == 2 && call(63, accepted, (long)buf, 1, 0) == 1
                && buf[0] == 'x',
            "TCP read stream prefix");
    close(c);
    require(call(63, accepted, (long)buf, 8, 0) == 1 && buf[0] == 'y'
                && call(63, accepted, (long)buf, 8, 0) == 0,
            "TCP drains queued data before EOF");
    close(accepted);
    close(s);
    out("IPV4 LOOPBACK UDP TCP FLAGS AND TIMEOUT OK\n");
}

static void test_boot_file_quota(void)
{
    const long half = 128 * 1024 * 1024;
    const long file_limit = 256 * 1024 * 1024;
    const char *paths[] = {"/tmp/quota-a", "/tmp/quota-b", "/tmp/quota-c"};
    long files[3];
    for (int i = 0; i < 3; ++i) {
        files[i] = call(56, -100, (long)paths[i], 0xc2, 0600);
        require(files[i] >= 0, "create quota fixture file");
    }
    require(call(46, files[0], file_limit, 0, 0) == 0, "allocate per-file quota");
    require(call(68, files[0], (long)"x", 1, file_limit - 1) == 1,
            "write last byte of per-file quota");
    require(call(46, files[0], file_limit + 1, 0, 0) == -27, "per-file limit");
    require(call(64, files[2], (long)"x", 1, 0) == -28, "aggregate frame-backed quota");
    require(call(46, files[0], half, 0, 0) == 0, "shrink first file to half quota");
    require(call(46, files[1], half, 0, 0) == 0, "allocate remaining boot quota");
    require(call(64, files[2], (long)"x", 1, 0) == -28, "aggregate two-file quota");
    require(call(46, files[1], 0, 0, 0) == 0
                && call(64, files[2], (long)"x", 1, 0) == 1,
            "released capacity is reusable");
    for (int i = 0; i < 3; ++i) {
        close(files[i]);
        require(call(35, -100, (long)paths[i], 0, 0) == 0, "remove quota fixture file");
    }
    out("BOOT RAMFS FOUR MIB AND AGGREGATE QUOTA OK\n");
}

static void test_sysv_shm_and_sync(void)
{
    require(call(81, 0, 0, 0, 0) == 0, "sync succeeds");
    require(call(194, 0, 0, 01000 | 0600, 0) == -22, "zero-sized shmget rejected");
    require(call(194, 0x1234, 4096, 0600, 0) == -2, "missing keyed shmget ENOENT");

    long keyed = call(194, 0x1234, 8192, 01000 | 0600, 0);
    require(keyed > 0, "create keyed shm segment");
    require(call(194, 0x1234, 8192, 01000 | 02000 | 0600, 0) == -17, "IPC_EXCL EEXIST");
    require(call(194, 0x1234, 8193, 0, 0) == -22, "oversized lookup EINVAL");
    require(call(194, 0x1234, 4096, 0, 0) == keyed, "existing keyed lookup matches");

    long addr = call(196, keyed, 0, 0, 0);
    require(addr > 0 && (addr & 4095) == 0, "shmat returns page-aligned address");
    volatile unsigned long *slot = (volatile unsigned long *)addr;
    require(slot[0] == 0 && slot[512] == 0, "shm pages start zeroed");
    slot[0] = 0x1122334455667788UL;
    slot[512] = 0xabcdef0123456789UL;

    long child = fork();
    if (child == 0) {
        require(slot[0] == 0x1122334455667788UL && slot[512] == 0xabcdef0123456789UL,
                "child observes parent shm writes");
        slot[0] = 0x55aa55aa12345678UL;
        slot[512] = 0xfeedfacecafebeefUL;
        end(0);
    }
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "wait shm child");
    require(slot[0] == 0x55aa55aa12345678UL && slot[512] == 0xfeedfacecafebeefUL,
            "parent observes child shm writes");

    unsigned char ds[112];
    for (int i = 0; i < 112; ++i) {
        ds[i] = 0xaa;
    }
    require(call(195, keyed, 2, (long)ds, 0) == 0, "shmctl IPC_STAT");
    unsigned long segsz = *(unsigned long *)(ds + 48);
    unsigned long nattch = *(unsigned long *)(ds + 88);
    require(segsz == 8192 && nattch == 1, "IPC_STAT size and nattch after child exit");

    long ro = call(196, keyed, 0, 010000, 0);
    require(ro > 0 && ro != addr && *(volatile unsigned long *)ro == 0x55aa55aa12345678UL,
            "SHM_RDONLY attach reads shared data");
    require(call(197, ro, 0, 0, 0) == 0, "detach readonly shm");
    require(call(195, keyed, 0, 0, 0) == 0, "shmctl IPC_RMID while attached");
    require(slot[0] == 0x55aa55aa12345678UL, "attached mapping survives RMID");
    require(call(197, addr, 0, 0, 0) == 0, "shmdt succeeds");
    require(call(197, addr, 0, 0, 0) == -22, "second shmdt EINVAL");
    require(call(195, keyed, 2, (long)ds, 0) == -22, "removed shm reclaimed after last detach");
    out("SYSV SHM SYNC FORK STAT RMID AND REAP OK\n");
}

static void test_sched_rt_mlock_and_socketpair(void)
{
    require(call(125, 1, 0, 0, 0) == 99 && call(126, 1, 0, 0, 0) == 1,
            "SCHED_FIFO priority bounds");
    require(call(125, 0, 0, 0, 0) == 0 && call(126, 0, 0, 0, 0) == 0,
            "SCHED_OTHER priority bounds");
    require(call(125, 99, 0, 0, 0) == -22, "invalid sched policy rejected");

    int param = 50;
    require(call(119, 0, 1 | 0x40000000, (long)&param, 0) == 0,
            "sched_setscheduler FIFO with RESET_ON_FORK");
    require(call(120, 0, 0, 0, 0) == (1 | 0x40000000), "sched_getscheduler readback");
    int got = -1;
    require(call(121, 0, (long)&got, 0, 0) == 0 && got == 50, "sched_getparam readback");
    param = 100;
    require(call(118, 0, (long)&param, 0, 0) == -22, "out-of-range RT prio rejected");
    param = 40;
    require(call(118, 0, (long)&param, 0, 0) == 0, "sched_setparam updates prio");

    unsigned long mask = 1;
    require(call(122, 0, sizeof(mask), (long)&mask, 0) == 0, "sched_setaffinity CPU 0");
    mask = 0;
    require(call(122, 0, sizeof(mask), (long)&mask, 0) == -22, "empty affinity rejected");

    require(call(230, 0, 0, 0, 0) == -22 && call(230, 3, 0, 0, 0) == 0
                && call(231, 0, 0, 0, 0) == 0,
            "mlockall and munlockall");
    require(call(228, (long)&got, 4, 0, 0) == 0 && call(229, (long)&got, 4, 0, 0) == 0,
            "mlock and munlock");

    int sv[2] = {-1, -1};
    require(call(199, 1, 1 | 0x80000, 0, (long)sv) == 0 && sv[0] >= 0 && sv[1] >= 0,
            "AF_UNIX SOCK_STREAM socketpair");
    require(call(25, sv[0], 1, 0, 0) == 1 && call(25, sv[1], 1, 0, 0) == 1,
            "socketpair CLOEXEC");

    long child = fork();
    if (child == 0) {
        int cprio = -1;
        require(call(120, 0, 0, 0, 0) == 0
                    && call(121, 0, (long)&cprio, 0, 0) == 0 && cprio == 0,
                "SCHED_RESET_ON_FORK resets child");
        close(sv[0]);
        char buf[4] = {0};
        require(call(63, sv[1], (long)buf, 4, 0) == 2 && buf[0] == 'h' && buf[1] == 'i',
                "child reads socketpair");
        require(call(64, sv[1], (long)"ok", 2, 0) == 2, "child writes socketpair");
        close(sv[1]);
        end(0);
    }
    close(sv[1]);
    require(call(64, sv[0], (long)"hi", 2, 0) == 2, "parent writes socketpair");
    char reply[4] = {0};
    require(call(63, sv[0], (long)reply, 4, 0) == 2 && reply[0] == 'o' && reply[1] == 'k',
            "parent reads socketpair reply");
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "wait socketpair child");
    require(call(63, sv[0], (long)reply, 4, 0) == 0, "socketpair EOF after peer close");
    close(sv[0]);

    param = 0;
    require(call(119, 0, 0, (long)&param, 0) == 0, "restore SCHED_OTHER");
    out("SCHED RT MLOCK AND UNIX SOCKETPAIR OK\n");
}

static volatile int usr1_hits = 0;
static void usr1_handler(int sig)
{
    if (sig == 10) {
        usr1_hits += 1;
    }
}

static void test_mkdir_root_and_sigusr1(long me)
{
    require(call(34, -100, (long)"/", 0755, 0) == -17, "mkdir root returns EEXIST");
    require(call(34, -100, (long)"/tmp/mk-sub", 0755, 0) == 0, "mkdir subdir");
    require(call(35, -100, (long)"/tmp/mk-sub", 0x200, 0) == 0, "rmdir subdir");

    unsigned long act[4] = {(unsigned long)usr1_handler, 0x10000000UL, 0, 0};
    require(call(134, 10, (long)act, 0, 8) == 0, "install SIGUSR1 SA_RESTART handler");
    usr1_hits = 0;
    require(call(129, me, 10, 0, 0) == 0 && usr1_hits == 1, "caught SIGUSR1 delivered");

    long child = fork();
    if (child == 0) {
        require(call(129, me, 10, 0, 0) == 0, "child sends SIGUSR1 to waiting parent");
        end(0);
    }
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0 && usr1_hits == 2,
            "SA_RESTART restarts wait4 after SIGUSR1");

    act[0] = 0;
    act[1] = 0;
    require(call(134, 10, (long)act, 0, 8) == 0, "restore SIGUSR1 default");
    out("MKDIR ROOT EEXIST AND CAUGHT SIGUSR1 OK\n");
}

static volatile unsigned long segv_target = 0;
static volatile unsigned long segv_seen_addr = 0;
static volatile int segv_hits = 0;

static void segv_handler(int sig, unsigned char *info, void *ucontext)
{
    (void)ucontext;
    if (sig == 11) {
        segv_hits += 1;
        segv_seen_addr = *(unsigned long *)(info + 16);
        require(call(226, (long)segv_target, 4096, 1, 0) == 0, "mprotect PROT_READ in SIGSEGV");
    }
}

static void test_ro_shared_mmap_and_caught_sigsegv(void)
{
    long fd = call(56, -100, (long)"/musl/basic/proc_stat_probe", 0, 0);
    require(fd >= 0, "open readonly lower disk file");
    long map = call6(222, 0, 4096, 1, 1, fd, 0);
    require(map > 0 && (map & 4095) == 0, "readonly MAP_SHARED on lower disk file");
    volatile unsigned char *bytes = (volatile unsigned char *)map;
    require(bytes[0] == 0x7f && bytes[1] == 'E' && bytes[2] == 'L' && bytes[3] == 'F',
            "readonly MAP_SHARED reads ELF magic");
    require(call6(222, 0, 4096, 3, 1, fd, 0) == -13, "writable MAP_SHARED on readonly file EACCES");
    close(fd);

    segv_target = (unsigned long)map;
    segv_seen_addr = 0;
    segv_hits = 0;
    unsigned long act[4] = {(unsigned long)segv_handler, 4 /* SA_SIGINFO */, 0, 0};
    require(call(134, 11, (long)act, 0, 8) == 0, "install SIGSEGV handler");
    require(call(226, map, 4096, 0, 0) == 0, "mprotect PROT_NONE before fault");
    unsigned char first = bytes[0];
    require(segv_hits == 1 && segv_seen_addr == (unsigned long)map && first == 0x7f,
            "caught SIGSEGV recovers and re-executes faulting load");
    act[0] = 0;
    act[1] = 0;
    require(call(134, 11, (long)act, 0, 8) == 0, "restore SIGSEGV default");
    require(call(215, map, 4096, 0, 0) == 0, "unmap readonly MAP_SHARED");
    out("RO SHARED MMAP AND CAUGHT SIGSEGV RECOVERY OK\n");
}

static void expect_bytes(long fd, const unsigned char *expected, long length)
{
    unsigned char bytes[4096];
    while (length > 0) {
        long chunk = length < (long)sizeof(bytes) ? length : (long)sizeof(bytes);
        require(call(63, fd, (long)bytes, chunk, 0) == chunk, "read transfer bytes");
        for (long i = 0; i < chunk; ++i) {
            require(bytes[i] == expected[i], "transfer byte order");
        }
        expected += chunk;
        length -= chunk;
    }
}

static void test_large_write_and_sendfile(long me, long parent)
{
    const long page = 4096;
    const long length = 2 * page;
    const char *src = "/tmp/sendfile-source";
    const char *dst = "/tmp/sendfile-destination";
    long source = call(56, -100, (long)src, 0xc2, 0600);
    long dest = call(56, -100, (long)dst, 0xc2, 0600);
    require(source >= 0 && dest >= 0, "create sendfile fixtures");
    long map = call6(222, 0, 3 * page, 3, 0x22, -1, 0);
    require(map > 0, "map write pages");
    unsigned char *data = (unsigned char *)map;
    for (long i = 0; i < length; ++i) {
        data[i] = (unsigned char)(i / page * 71 + i * 13);
    }
    require(call(226, map + length, page, 0, 0) == 0, "protect write guard page");
    require(call(64, source, map, length, 0) == length
                && call(62, source, 0, 2, 0) == length,
            "one 8192-byte write grows file");
    require(call(62, source, length - 8, 0, 0) == length - 8
                && call(64, source, map + length - 8, 16, 0) == 8
                && call(62, source, 0, 1, 0) == length
                && call(64, source, map + length, 1, 0) == -14,
            "write preserves progress before EFAULT");
    long append = call(56, -100, (long)src, 0x401, 0);
    require(append >= 0 && call(64, append, map, length, 0) == length
                && call(62, append, 0, 1, 0) == 2 * length
                && call(46, source, length, 0, 0) == 0,
            "large append starts at EOF");
    require(call(62, source, 0, 0, 0) == 0 && call(71, dest, source, 0, length + 1) == length
                && call(62, source, 0, 1, 0) == length && call(62, dest, 0, 1, 0) == length
                && call(71, dest, source, 0, 1) == 0,
            "sendfile copies 8192 bytes and advances both offsets to EOF");
    require(call(62, dest, 0, 0, 0) == 0, "rewind copied file");
    expect_bytes(dest, data, length);

    long offset = length - 3;
    require(call(71, dest, source, (long)&offset, 8) == 3 && offset == length
                && call(62, source, 0, 1, 0) == length
                && call(62, dest, 0, 1, 0) == length + 3,
            "explicit sendfile offset copies out independently of input FD");
    require(call(62, dest, length, 0, 0) == length, "seek appended bytes");
    expect_bytes(dest, data + length - 3, 3);

    offset = -1;
    require(call(71, dest, source, (long)&offset, 1) == -22, "negative sendfile offset");
    offset = 0;
    require(call(71, dest, source, map + length, 1) == -14
                && call(71, append, source, (long)&offset, 1) == -22
                && call(71, dest, append, (long)&offset, 1) == -9
                && offset == 0 && call(62, dest, 0, 1, 0) == length + 3,
            "sendfile rejects bad offset address, O_APPEND, and wrong input mode");
    close(append);

    int pipefd[2];
    require(call(59, (long)pipefd, 0x800, 0, 0) == 0, "sendfile nonblocking pipe");
    long pcap = call(25, pipefd[0], 1032, 0, 0);
    require(pcap >= page && (pcap % page) == 0, "sendfile pipe capacity");
    for (long f = 0; f < pcap - page; f += page) {
        require(call(64, pipefd[1], map, page, 0) == page, "prefill nonblocking sendfile pipe");
    }
    require(call(71, pipefd[1], source, (long)&offset, length) == page && offset == page,
            "sendfile commits only pipe capacity");
    require(call(71, pipefd[1], source, (long)&offset, page) == -11 && offset == page,
            "full nonblocking pipe preserves source offset");
    for (long f = 0; f < pcap - page; f += page) {
        expect_bytes(pipefd[0], data, page);
    }
    expect_bytes(pipefd[0], data, page);
    require(call(71, pipefd[1], source, (long)&offset, page) == page && offset == length,
            "sendfile resumes at next byte");
    expect_bytes(pipefd[0], data + page, page);
    close(pipefd[0]);
    close(pipefd[1]);

    require(call(59, (long)pipefd, 0, 0, 0) == 0, "open blocking sendfile pipe");
    for (long f = 0; f < pcap; f += page) {
        require(call(64, pipefd[1], map, page, 0) == page, "fill blocking sendfile pipe");
    }
    require(call(62, source, 0, 0, 0) == 0, "rewind shared input for pipe");
    long child = fork();
    if (child == 0) {
        close(pipefd[1]);
        close(await_state(me, parent, 'S'));
        require(call(62, source, 0, 1, 0) == page, "blocked sendfile has not consumed input");
        for (long f = 0; f < pcap; f += page) {
            expect_bytes(pipefd[0], data, page);
        }
        expect_bytes(pipefd[0], data + page, page);
        close(pipefd[0]);
        end(0);
    }
    close(pipefd[0]);
    require(call(62, source, page, 0, 0) == page
                && call(71, pipefd[1], source, 0, page) == page
                && call(62, source, 0, 1, 0) == length,
            "blocked sendfile completes once pipe reader makes room");
    close(pipefd[1]);
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0,
            "reap sendfile pipe reader");

    int sockets[2];
    require(call(199, 1, 1, 0, (long)sockets) == 0, "sendfile socketpair");
    offset = 0;
    require(call(71, sockets[0], source, (long)&offset, length) == length && offset == length,
            "sendfile crosses page boundary on stream socket");
    expect_bytes(sockets[1], data, length);
    close(sockets[0]);
    close(sockets[1]);

    long lower = call(56, -100, (long)"/musl/basic/proc_stat_probe", 0, 0);
    long null = call(56, -100, (long)"/dev/null", 1, 0);
    require(lower >= 0 && null >= 0 && call(71, null, lower, 0, 4) == 4
                && call(62, lower, 0, 1, 0) == 4, "sendfile from read-only lower to null");
    close(null);
    close(lower);
    close(dest);
    close(source);
    require(call(35, -100, (long)src, 0, 0) == 0 && call(35, -100, (long)dst, 0, 0) == 0
                && call(215, map, 3 * page, 0, 0) == 0,
            "release sendfile fixtures");
    out("LARGE WRITE AND SENDFILE FILE PIPE SOCKET OK\n");
}

static void test_large_read(void)
{
    const long length = 65536;
    const char *path = "/tmp/large-read";
    long file = call(56, -100, (long)path, 0xc2, 0600);
    require(file >= 0, "create large read fixture");
    long map = call6(222, 0, 2 * length + 4096, 3, 0x22, -1, 0);
    require(map > 0, "map large read pages");
    unsigned char *source = (unsigned char *)map;
    unsigned char *dest = source + length;
    for (long i = 0; i < length; ++i) {
        source[i] = (unsigned char)(i / 4096 * 37 + i * 11);
        dest[i] = (unsigned char)~source[i];
    }

    require(call(64, file, map, length, 0) == length && call(62, file, 0, 0, 0) == 0,
            "populate 64 KiB read fixture");
    long alias = call(23, file, 0, 0, 0);
    require(alias >= 0 && call(63, file, (long)dest, length, 0) == length
                && call(62, alias, 0, 1, 0) == length,
            "one 64 KiB read advances shared description");
    for (long i = 0; i < length; ++i) {
        require(dest[i] == source[i], "64 KiB read contents");
    }
    close(alias);

    long guard = map + 2 * length;
    require(call(226, guard, 4096, 0, 0) == 0, "protect read guard page");
    require(call(63, file, guard, length, 0) == 0
                && call(62, file, length - 3, 0, 0) == length - 3
                && call(63, file, guard - 3, length, 0) == 3,
            "EOF clamps read without touching guard");
    require(call(62, file, 0, 0, 0) == 0
                && call(63, file, guard, 1, 0) == -14
                && call(62, file, 0, 1, 0) == 0
                && call(63, file, guard - 7, 16, 0) == 7
                && call(62, file, 0, 1, 0) == 7,
            "read preserves only the successful prefix on EFAULT");
    for (long i = 0; i < 7; ++i) {
        require(dest[length - 7 + i] == source[i], "unaligned read prefix contents");
    }
    close(file);
    require(call(35, -100, (long)path, 0, 0) == 0, "remove large read fixture");

    long lower = call(56, -100, (long)"/musl/basic/proc_stat_probe", 0, 0);
    require(lower >= 0 && call(62, lower, 17, 0, 0) == 17
                && call(63, lower, (long)dest, 8192, 0) == 8192
                && call(67, lower, map, 4096, 17) == 4096
                && call(67, lower, map + 4096, 4096, 4113) == 4096
                && call(62, lower, 0, 1, 0) == 8209,
            "cross-block read from lower disk preserves positioned read cursor");
    for (long i = 0; i < 8192; ++i) {
        require(dest[i] == source[i], "lower read matches positioned chunks");
    }
    close(lower);
    require(call(215, map, 2 * length + 4096, 0, 0) == 0, "unmap large read buffer");
    out("LARGE READ RAM DISK FAULT EOF AND SHARED OFFSET OK\n");
}

static void test_mremap_private_anonymous(void)
{
    const long page = 4096;
    long base = call6(222, 0, 4 * page, 0, 0x22, -1, 0);
    require(base > 0 && call(215, base, 2 * page, 0, 0) == 0, "reserve remap guard");
    require(call6(222, base, page, 3, 0x100022, -1, 0) == base, "map remap source");
    volatile unsigned char *source = (volatile unsigned char *)base;
    source[0] = 0x41;
    source[page - 1] = 0x52;
    require(call(216, base, page, 2 * page, 0) == base, "grow remap in place");
    require(source[0] == 0x41 && source[page - 1] == 0x52
            && source[page] == 0 && source[2 * page - 1] == 0, "grow preserves and zeroes");
    source[page] = 0x63;
    require(call(216, base, 2 * page, 3 * page, 0) == -12 && source[page] == 0x63,
            "blocked remap growth leaves source intact");
    require(call(216, base + 1, page, page, 0) == -22
            && call(216, base, 2 * page, 0, 0) == -22
            && call(216, base, 2 * page, 2 * page, 8) == -22,
            "remap rejects invalid alignment, size and flags");

    long moved = call(216, base, 2 * page, 3 * page, 1);
    require(moved > 0 && moved != base, "relocate blocked growth");
    volatile unsigned char *dest = (volatile unsigned char *)moved;
    require(dest[0] == 0x41 && dest[page - 1] == 0x52 && dest[page] == 0x63
            && dest[2 * page] == 0 && dest[3 * page - 1] == 0, "move retains bytes and zeroes tail");
    require(call(226, base, 2 * page, 1, 0) == -12, "move releases old mappings");
    require(call(216, moved, 3 * page, page - 17, 0) == moved && dest[page - 1] == 0x52
            && call(226, moved + page, page, 1, 0) == -12, "shrink rounds and releases tail");
    require(call(226, base + 2 * page, 2 * page, 3, 0) == 0, "blocked guard still reserved");
    require(call(215, moved, page, 0, 0) == 0
            && call(215, base + 2 * page, 2 * page, 0, 0) == 0, "release remap fixtures");
    out("MREMAP PRIVATE GROW MOVE SHRINK AND GUARD OK\n");
}

static void test_exec_proc_self_exe(void)
{
    char *av_bad[] = {"bad", 0};
    char *ev[] = {0};
    require(call(221, (long)"/proc/999999/exe", (long)av_bad, (long)ev, 0) == -2,
            "foreign proc exe returns ENOENT");

    for (int by_pid = 0; by_pid <= 1; ++by_pid) {
        int fds[2];
        require(call(59, (long)fds, 0, 0, 0) == 0, "proc exe pipe");
        long child = fork();
        if (child == 0) {
            close(fds[0]);
            require(call(24, fds[1], 42, 0, 0) == 42, "dup3 sentinel fd 42");
            close(fds[1]);
            char path[32];
            const char *exec_path = "/proc/self/exe";
            if (by_pid) {
                long cpid = call(172, 0, 0, 0, 0);
                const char *prefix = "/proc/";
                const char *suffix = "/exe";
                char digits[16];
                long n = 0, d = 0;
                while (prefix[n]) {
                    path[n] = prefix[n];
                    ++n;
                }
                do {
                    digits[d++] = (char)('0' + (cpid % 10));
                    cpid /= 10;
                } while (cpid > 0);
                while (d > 0) {
                    path[n++] = digits[--d];
                }
                for (long i = 0; suffix[i]; ++i) {
                    path[n++] = suffix[i];
                }
                path[n] = 0;
                exec_path = path;
            }
            char *av[] = {"proc_exe_reexec", 0};
            call(221, (long)exec_path, (long)av, (long)ev, 0);
            require(0, "execve /proc/*/exe must not return");
        }
        close(fds[1]);
        char byte = 0;
        require(call(63, fds[0], (long)&byte, 1, 0) == 1 && byte == 'E',
                "re-exec child wrote sentinel byte");
        close(fds[0]);
        int status = -1;
        require(call(260, child, (long)&status, 0, 0) == child && status == (42 << 8),
                "re-exec child exited 42");
    }
    out("EXEC PROC SELF EXE AND PID EXE OK\n");
}

__attribute__((noreturn)) void _start(void)
{
    if (call(25, 42, 1, 0, 0) >= 0) {
        char link[64];
        long len = call(78, -100, (long)"/proc/self/exe", (long)link, sizeof(link));
        const char *expected = "/musl/basic/proc_stat_probe";
        long elen = 0;
        while (expected[elen]) {
            ++elen;
        }
        require(len == elen, "re-exec readlinkat /proc/self/exe len");
        for (long i = 0; i < elen; ++i) {
            require(link[i] == expected[i], "re-exec readlinkat /proc/self/exe target");
        }
        require(call(64, 42, (long)"E", 1, 0) == 1, "re-exec write sentinel");
        close(42);
        end(42);
    }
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
    test_memory_devices();
    test_dev_shm();
    test_loopback_sockets();
    test_boot_file_quota();
    test_sysv_shm_and_sync();
    test_sched_rt_mlock_and_socketpair();
    test_mkdir_root_and_sigusr1(me);
    test_ro_shared_mmap_and_caught_sigsegv();
    test_large_write_and_sendfile(me, parent);
    test_large_read();
    test_mremap_private_anonymous();
    test_exec_proc_self_exe();
    test_clock_environment();
    test_realtime_clock();
    test_clock_sleep(me);
    test_default_signals(me, parent);
    test_caught_sigint(me, parent);
    test_empty_ppoll(me, parent);
    test_pipe_poll_states();
    test_pipe_poll_wait(me, parent);
    test_pselect_sets();
    test_pselect_wait(me, parent);
    test_pipe_fcntl_ioctl(me);
    test_caught_sigpipe(me);
    test_futex_shared_and_errors(me);
    test_shared_anon_mmap_and_futex(me);
    end(0);
}
