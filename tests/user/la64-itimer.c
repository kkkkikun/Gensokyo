/* Dual-arch (riscv64 / loongarch64) ITIMER_REAL control and delivery probe. */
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

struct timeval { long sec, usec; };
struct itimerval { struct timeval interval, value; };
struct sigaction { long handler, flags, mask; };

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
        out("ITIMER FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static long get(struct itimerval *value)
{
    return call(102, 0, (long)value, 0, 0);
}

static long set(const struct itimerval *value, struct itimerval *old)
{
    return call(103, 0, (long)value, (long)old, 0);
}

static int active(struct itimerval value)
{
    return value.value.sec != 0 || value.value.usec != 0;
}

static void sleep_us(long usec)
{
    long timespec[2] = {usec / 1000000, usec % 1000000 * 1000};
    require(call(101, (long)timespec, 0, 0, 0) == 0, "nanosleep");
}

#if MODE == 4
static volatile int delivered;
#endif

static void alarm_handler(long signo)
{
#if MODE == 4
    delivered = (int)signo;
#else
    (void)signo;
    end(99);
#endif
}

static void action(long handler)
{
    struct sigaction setting = {handler, 0, 0};
    require(call(134, 14, (long)&setting, 0, 8) == 0, "sigaction");
}

__attribute__((noreturn)) void _start(void)
{
    struct itimerval old = {{0, 0}, {0, 0}};
    const struct itimerval short_delay = {{0, 0}, {0, 25000}};
#if MODE == 0
    const struct itimerval long_delay = {{0, 0}, {2, 0}};
    const struct itimerval bad_value = {{0, 0}, {0, 1000000}};
    const struct itimerval periodic = {{1, 0}, {1, 0}};
    action((long)alarm_handler);
    require(get(&old) == 0 && !active(old), "initially disarmed");
    require(set(&bad_value, 0) == -22, "invalid microseconds");
    require(set(&periodic, 0) == 0 && get(&old) == 0 && active(old)
            && old.interval.sec == 1 && old.interval.usec == 0, "periodic readback");
    require(set(0, &old) == 0 && active(old) && old.interval.sec == 1, "periodic disarm");
    require(set((void *)1, 0) == -14 && get(&old) == 0 && !active(old), "bad input");
    require(set(&long_delay, (void *)1) == -14 && get(&old) == 0 && active(old), "old copyout after commit");
    long child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork");
    if (child == 0) {
        require(get(&old) == 0 && !active(old), "fork timer not inherited");
        end(0);
    }
    int status = -1;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "wait");
    require(set(0, &old) == 0 && active(old), "disarm and return previous remaining time");
    require(get(&old) == 0 && !active(old), "now disarmed");
    struct itimerval aliased = long_delay;
    require(set(&aliased, &aliased) == 0 && !active(aliased), "old/new alias");
    require(get(&old) == 0 && active(old) && set(0, 0) == 0, "alias copied before output");
    action(1); /* SIG_IGN */
    require(set(&short_delay, 0) == 0, "arm ignored alarm");
    sleep_us(60000);
    require(get(&old) == 0 && !active(old), "ignored single-shot expired");
    action(0);
    out("ITIMER CONTROL OK\n");
    end(0);
#elif MODE == 1
    require(set(&short_delay, 0) == 0, "arm while spinning");
    out("ITIMER SPIN ARMED\n");
    for (;;) asm volatile("" ::: "memory");
#elif MODE == 2
    require(set(&short_delay, 0) == 0, "arm before long sleep");
    out("ITIMER SLEEP ARMED\n");
    sleep_us(60000000);
#elif MODE == 3
    long mask = 1L << 13;
    require(call(135, 0, (long)&mask, 0, 8) == 0, "block alarm");
    require(set(&short_delay, 0) == 0, "arm blocked alarm");
    sleep_us(60000);
    require(get(&old) == 0 && !active(old), "blocked alarm expired");
    out("ITIMER BLOCKED PENDING\n");
    call(135, 1, (long)&mask, 0, 8);
#elif MODE == 4
    action((long)alarm_handler);
    require(set(&short_delay, 0) == 0, "arm caught alarm");
    out("ITIMER CAUGHT ARMED\n");
    /* The only way out is a real signal followed by rt_sigreturn. */
    while (!delivered) asm volatile("" ::: "memory");
    require(delivered == 14, "handler signal number");
    require(get(&old) == 0 && !active(old), "caught alarm expired");
    out("ITIMER CAUGHT DELIVERED\n");
    end(0);
#endif
    require(0, "default alarm should terminate");
    end(99);
}
