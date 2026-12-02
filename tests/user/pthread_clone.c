/* Original raw ABI probe for CLONE_THREAD / clone3 / TLS / futex / tgkill / exit_group on RV64 and LA64. */
void *memset(void *dst, int c, __SIZE_TYPE__ n)
{
    unsigned char *p = (unsigned char *)dst;
    for (__SIZE_TYPE__ i = 0; i < n; ++i) {
        p[i] = (unsigned char)c;
    }
    return dst;
}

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

static unsigned long read_tp(void)
{
    unsigned long tp;
#if defined(__loongarch__)
    asm volatile("move %0, $r2" : "=r"(tp));
#else
    asm volatile("mv %0, tp" : "=r"(tp));
#endif
    return tp;
}

static void out(const char *text)
{
    long len = 0;
    while (text[len]) {
        ++len;
    }
    call(64, 1, (long)text, len, 0, 0, 0);
}

static __attribute__((noreturn)) void end_group(long code)
{
    call(94, code, 0, 0, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *context)
{
    if (!condition) {
        out("PTHREAD FAIL ");
        out(context);
        out("\n");
        end_group(99);
    }
}

#define CLONE_VM             0x00000100UL
#define CLONE_FS             0x00000200UL
#define CLONE_FILES          0x00000400UL
#define CLONE_SIGHAND        0x00000800UL
#define CLONE_THREAD         0x00010000UL
#define CLONE_SYSVSEM        0x00040000UL
#define CLONE_SETTLS         0x00080000UL
#define CLONE_PARENT_SETTID  0x00100000UL
#define CLONE_CHILD_CLEARTID 0x00200000UL
#define CLONE_DETACHED       0x00400000UL

#define THREAD_FLAGS (CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD | CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID)

#define FUTEX_WAIT_PRIVATE 128
#define FUTEX_WAKE_PRIVATE 129

typedef long (*thread_fn)(long);

struct clone_args {
    unsigned long long flags;
    unsigned long long pidfd;
    unsigned long long child_tid;
    unsigned long long parent_tid;
    unsigned long long exit_signal;
    unsigned long long stack;
    unsigned long long stack_size;
    unsigned long long tls;
    unsigned long long set_tid;
    unsigned long long set_tid_size;
    unsigned long long cgroup;
};
_Static_assert(sizeof(struct clone_args) == 88, "clone_args size");

static long spawn_clone(thread_fn fn, long arg, unsigned long flags,
                        unsigned long stack_base, unsigned long stack_bytes,
                        int *ptid, unsigned long tls, int *ctid)
{
    unsigned long top = (stack_base + stack_bytes) & ~15UL;
    top -= 16;
    ((long *)top)[0] = (long)fn;
    ((long *)top)[1] = arg;
#if defined(__loongarch__)
    register long a0 asm("$a0") = (long)flags;
    register long a1 asm("$a1") = (long)top;
    register long a2 asm("$a2") = (long)ptid;
    register long a3 asm("$a3") = (long)ctid;
    register long a4 asm("$a4") = (long)tls;
    register long a7 asm("$a7") = 220;
    asm volatile(
        "syscall 0\n"
        "bnez $a0, 1f\n"
        "ld.d $t0, $sp, 0\n"
        "ld.d $a0, $sp, 8\n"
        "addi.d $sp, $sp, 16\n"
        "jirl $ra, $t0, 0\n"
        "li.w $a7, 93\n"
        "syscall 0\n"
        "1:\n"
        : "+r"(a0)
        : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7)
        : "memory", "$t0", "$ra");
    return a0;
#else
    register long a0 asm("a0") = (long)flags;
    register long a1 asm("a1") = (long)top;
    register long a2 asm("a2") = (long)ptid;
    register long a3 asm("a3") = (long)tls;
    register long a4 asm("a4") = (long)ctid;
    register long a7 asm("a7") = 220;
    asm volatile(
        "ecall\n"
        "bnez a0, 1f\n"
        "ld t0, 0(sp)\n"
        "ld a0, 8(sp)\n"
        "addi sp, sp, 16\n"
        "jalr ra, t0, 0\n"
        "li a7, 93\n"
        "ecall\n"
        "1:\n"
        : "+r"(a0)
        : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7)
        : "memory", "t0", "ra");
    return a0;
#endif
}

static long spawn_clone3(thread_fn fn, long arg, struct clone_args *args,
                         unsigned long stack_base, unsigned long stack_bytes)
{
    unsigned long top = (stack_base + stack_bytes) & ~15UL;
    top -= 16;
    ((long *)top)[0] = (long)fn;
    ((long *)top)[1] = arg;
    args->stack = stack_base;
    args->stack_size = top - stack_base;
#if defined(__loongarch__)
    register long a0 asm("$a0") = (long)args;
    register long a1 asm("$a1") = sizeof(*args);
    register long a7 asm("$a7") = 435;
    asm volatile(
        "syscall 0\n"
        "bnez $a0, 1f\n"
        "ld.d $t0, $sp, 0\n"
        "ld.d $a0, $sp, 8\n"
        "addi.d $sp, $sp, 16\n"
        "jirl $ra, $t0, 0\n"
        "li.w $a7, 93\n"
        "syscall 0\n"
        "1:\n"
        : "+r"(a0)
        : "r"(a1), "r"(a7)
        : "memory", "$t0", "$ra");
    return a0;
#else
    register long a0 asm("a0") = (long)args;
    register long a1 asm("a1") = sizeof(*args);
    register long a7 asm("a7") = 435;
    asm volatile(
        "ecall\n"
        "bnez a0, 1f\n"
        "ld t0, 0(sp)\n"
        "ld a0, 8(sp)\n"
        "addi sp, sp, 16\n"
        "jalr ra, t0, 0\n"
        "li a7, 93\n"
        "ecall\n"
        "1:\n"
        : "+r"(a0)
        : "r"(a1), "r"(a7)
        : "memory", "t0", "ra");
    return a0;
#endif
}

struct sig_act {
    unsigned long handler;
    unsigned long flags;
    unsigned long mask;
};

static long main_pid;
static volatile int worker1_tid;
static volatile int worker1_done;
static int pipe_fds[2];
static char stacks[5][8192] __attribute__((aligned(16)));

static void sigint_handler(int sig)
{
    (void)sig;
}

static long worker1(long expected_tls)
{
    long pid = call(172, 0, 0, 0, 0, 0, 0);
    long tid = call(178, 0, 0, 0, 0, 0, 0);
    require(pid == main_pid, "worker1 shared getpid");
    require(tid > 0 && tid != main_pid && tid == worker1_tid, "worker1 distinct gettid");
    require(read_tp() == (unsigned long)expected_tls, "worker1 CLONE_SETTLS");

    /* Block SIGPIPE only in worker1; verify shared SIGINT handler visibility. */
    unsigned long set = 1UL << (13 - 1);
    require(call(135, 0, (long)&set, 0, 8, 0, 0) == 0, "worker1 sigprocmask");
    struct sig_act old_act = {0};
    require(call(134, 2, 0, (long)&old_act, 8, 0, 0) == 0 &&
            old_act.handler == (unsigned long)sigint_handler, "worker1 shared sigaction");

    char byte = 'T';
    require(call(64, pipe_fds[1], (long)&byte, 1, 0, 0, 0) == 1, "worker1 shared pipe write");
    worker1_done = 42;
    return 0;
}

static volatile int worker2_tid;
static volatile unsigned long worker2_sp_observed;

static long worker2(long expected_tls)
{
    long dummy = 0;
    worker2_sp_observed = (unsigned long)&dummy;
    require(call(172, 0, 0, 0, 0, 0, 0) == main_pid, "worker2 getpid");
    long tid = call(178, 0, 0, 0, 0, 0, 0);
    require(tid == worker2_tid && tid != main_pid, "worker2 gettid");
    require(read_tp() == (unsigned long)expected_tls, "worker2 clone3 tls");
    return 0;
}

static volatile int barrier_count;
static volatile int barrier_go;
static volatile int worker_fork_ok;

static long barrier_worker(long idx)
{
    __sync_fetch_and_add(&barrier_count, 1);
    call(98, (long)&barrier_count, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0);
    while (barrier_go == 0) {
        call(98, (long)&barrier_go, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0);
    }
    if (idx == 0) {
        long child = call(220, 17, 0, 0, 0, 0, 0);
        require(child >= 0, "fork from thread");
        if (child == 0) {
            long cpid = call(172, 0, 0, 0, 0, 0, 0);
            long ctid = call(178, 0, 0, 0, 0, 0, 0);
            require(cpid == ctid && cpid != main_pid, "forked child pid==tid");
            call(93, 7, 0, 0, 0, 0, 0);
        }
        int status = 0;
        require(call(260, child, (long)&status, 0, 0, 0, 0) == child && ((status >> 8) & 0xff) == 7,
                "reap child forked by worker");
        worker_fork_ok = 1;
    }
    return 0;
}

static int eq_bytes(const char *a, const char *b, long len)
{
    for (long i = 0; i < len; ++i) {
        if (a[i] != b[i]) {
            return 0;
        }
    }
    return 1;
}

static long decimal_len(long val, char *out)
{
    char rev[24];
    int i = 0;
    unsigned long v = (unsigned long)val;
    do {
        rev[i++] = (char)('0' + (v % 10));
        v /= 10;
    } while (v != 0);
    for (int j = 0; j < i; ++j) {
        out[j] = rev[i - 1 - j];
    }
    return i;
}

static __attribute__((noinline)) void check_demand_stack(void)
{
    volatile unsigned char big[128 * 1024];
    big[0] = 0x5a;
    big[64 * 1024] = 0xa5;
    big[sizeof(big) - 1] = 0x3c;
    require(big[0] == 0x5a && big[64 * 1024] == 0xa5 && big[sizeof(big) - 1] == 0x3c,
            "demand stack 128 KiB growth");
}

static void check_vm_smaps_readlink(long pid)
{
    check_demand_stack();

    /* Large brk (> 2 MiB) and shrink back. */
    long brk0 = call(214, 0, 0, 0, 0, 0, 0);
    require(brk0 > 0, "brk query");
    long brk1 = call(214, brk0 + 3 * 1024 * 1024L, 0, 0, 0, 0, 0);
    require(brk1 == brk0 + 3 * 1024 * 1024L, "brk grow 3 MiB");
    volatile unsigned char *heap = (volatile unsigned char *)brk0;
    heap[0] = 11;
    heap[2 * 1024 * 1024L + 17] = 22;
    require(heap[0] == 11 && heap[2 * 1024 * 1024L + 17] == 22, "brk 3 MiB rw");
    require(call(214, brk0, 0, 0, 0, 0, 0) == brk0, "brk shrink restore");

    /* Rapid mmap/munmap churn + 32 MiB anonymous mapping. */
    for (int i = 0; i < 256; ++i) {
        long p = call(222, 0, 16384, 3, 0x22, -1, 0);
        require(p > 0, "mmap churn");
        require(call(215, p, 16384, 0, 0, 0, 0) == 0, "munmap churn");
    }
    long big = call(222, 0, 32 * 1024 * 1024L, 3, 0x22, -1, 0);
    require(big > 0, "mmap 32 MiB");
    volatile unsigned char *bp = (volatile unsigned char *)big;
    bp[0] = 0x77;
    bp[32 * 1024 * 1024L - 1] = 0x88;
    require(bp[0] == 0x77 && bp[32 * 1024 * 1024L - 1] == 0x88, "mmap 32 MiB rw");

    /* /proc/self/smaps while 32 MiB mapping is active. */
    long sfd = call(56, -100, (long)"/proc/self/smaps", 0, 0, 0, 0);
    require(sfd >= 0, "open /proc/self/smaps");
    char sbuf[256];
    long sn = call(63, sfd, (long)sbuf, sizeof(sbuf) - 1, 0, 0, 0);
    require(sn > 20, "read /proc/self/smaps");
    sbuf[sn] = 0;
    int has_heap = 0, has_size = 0, has_rss = 0, has_dirty = 0;
    for (long i = 0; i < sn; ++i) {
        if (i + 6 <= sn && eq_bytes(sbuf + i, "[heap]", 6)) has_heap = 1;
        if (i + 5 <= sn && eq_bytes(sbuf + i, "Size:", 5)) has_size = 1;
        if (i + 4 <= sn && eq_bytes(sbuf + i, "Rss:", 4)) has_rss = 1;
        if (i + 14 <= sn && eq_bytes(sbuf + i, "Private_Dirty:", 14)) has_dirty = 1;
    }
    require(has_heap && has_size && has_rss && has_dirty, "smaps fields");
    require(call(57, sfd, 0, 0, 0, 0, 0) == 0, "close /proc/self/smaps");
    require(call(215, big, 32 * 1024 * 1024L, 0, 0, 0, 0) == 0, "munmap 32 MiB");

    /* readlinkat(78) on /proc/self, /proc/self/exe, and errors. */
    char pid_txt[24], rbuf[64];
    long plen = decimal_len(pid, pid_txt);
    long rlen = call(78, -100, (long)"/proc/self", (long)rbuf, sizeof(rbuf), 0, 0);
    require(rlen == plen && eq_bytes(rbuf, pid_txt, plen), "readlinkat /proc/self");
    const char *expected_exe = "/musl/basic/pthread_probe";
    long elen = 0;
    while (expected_exe[elen]) ++elen;
    rlen = call(78, -100, (long)"/proc/self/exe", (long)rbuf, sizeof(rbuf), 0, 0);
    require(rlen == elen && eq_bytes(rbuf, expected_exe, elen), "readlinkat /proc/self/exe");
    require(call(78, -100, (long)"/proc/self/smaps", (long)rbuf, sizeof(rbuf), 0, 0) == -22,
            "readlinkat regular file EINVAL");
    require(call(78, -100, (long)"/missing_symlink", (long)rbuf, sizeof(rbuf), 0, 0) == -2,
            "readlinkat missing ENOENT");
    require(call(78, -100, (long)"/proc/self", (long)rbuf, 0, 0, 0) == -22,
            "readlinkat zero bufsiz EINVAL");
    require(call(78, -100, (long)"/proc/self", 1, 16, 0, 0) == -14,
            "readlinkat EFAULT");

    /* madvise(233): MADV_NORMAL / MADV_DONTNEED and error validation. */
    long mad = call(222, 0, 8192, 3, 0x22, -1, 0);
    require(mad > 0, "madvise test mmap");
    volatile unsigned char *mp = (volatile unsigned char *)mad;
    for (int i = 0; i < 8192; ++i) {
        mp[i] = 0x5a;
    }
    require(call(233, mad, 4096, 0 /* MADV_NORMAL */, 0, 0, 0) == 0, "madvise MADV_NORMAL");
    require(mp[0] == 0x5a && mp[4095] == 0x5a, "MADV_NORMAL preserves data");
    require(call(233, mad, 4096, 4 /* MADV_DONTNEED */, 0, 0, 0) == 0, "madvise MADV_DONTNEED");
    require(mp[0] == 0 && mp[4095] == 0 && mp[4096] == 0x5a && mp[8191] == 0x5a,
            "MADV_DONTNEED zeroes target page only");
    require(call(233, mad + 1, 4096, 4, 0, 0, 0) == -22, "madvise unaligned EINVAL");
    require(call(233, mad, 4096, 999, 0, 0, 0) == -22, "madvise invalid advice EINVAL");
    mp[0] = 0x3c;
    require(call(215, mad + 4096, 4096, 0, 0, 0, 0) == 0, "madvise unmap second page");
    require(call(233, mad, 8192, 4, 0, 0, 0) == -12, "madvise unmapped range ENOMEM");
    require(mp[0] == 0x3c, "madvise failing gap leaves prefix untouched");
    require(call(215, mad, 4096, 0, 0, 0, 0) == 0, "madvise munmap cleanup");

    /* 64 MiB aligned PROT_NONE arena reservation + partial mprotect(RW) activation. */
    long arena = call(222, 0, 64 * 1024 * 1024L, 0, 0x22, -1, 0);
    require(arena > 0 && (arena & ((64 * 1024 * 1024L) - 1)) == 0, "mmap 64 MiB PROT_NONE aligned");
    require(call(226, arena, 128 * 1024L, 3, 0, 0, 0) == 0, "mprotect 128 KiB RW in PROT_NONE arena");
    volatile unsigned char *ap = (volatile unsigned char *)arena;
    require(ap[0] == 0 && ap[128 * 1024L - 1] == 0, "promoted arena zeroed");
    ap[0] = 0x55;
    ap[128 * 1024L - 1] = 0xaa;
    require(ap[0] == 0x55 && ap[128 * 1024L - 1] == 0xaa, "promoted arena rw");
    require(call(215, arena, 64 * 1024 * 1024L, 0, 0, 0, 0) == 0, "munmap 64 MiB arena");
}

static volatile int preempt_ticks;
static volatile int preempt_stop;

static long preempt_worker(long unused)
{
    (void)unused;
    while (__atomic_load_n(&preempt_stop, __ATOMIC_ACQUIRE) == 0) {
        __atomic_add_fetch(&preempt_ticks, 1, __ATOMIC_RELAXED);
    }
    return 0;
}

static int exit_group_waiter = 1;
static long exit_group_worker(long unused)
{
    (void)unused;
    out("PTHREAD CLONE ABI AND CLEANUP OK\n");
    call(94, 0, 0, 0, 0, 0, 0);
    return 1;
}

static unsigned int private_futex_source, private_futex_target;

static long private_requeue_waiter(long unused)
{
    (void)unused;
    require(call(98, (long)&private_futex_source, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0) == 0,
            "private requeue resumes waiter");
    return 0;
}

static void check_private_futex_requeue(void)
{
    int child_tid = 1;
    long worker = spawn_clone(private_requeue_waiter, 0, THREAD_FLAGS,
                              (unsigned long)stacks[0], sizeof(stacks[0]),
                              &child_tid, 0, &child_tid);
    require(worker > 0, "spawn private requeue waiter");
    long moved = 0;
    for (int i = 0; i < 16 && moved == 0; ++i) {
        call(124, 0, 0, 0, 0, 0, 0);
        moved = call(98, (long)&private_futex_source, 3 | 128, 0, 1,
                     (long)&private_futex_target, 0);
    }
    require(moved == 1, "private requeue moves one waiter");
    require(call(98, (long)&private_futex_source, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) == 0,
            "private requeue clears source");
    require(call(98, (long)&private_futex_target, 1, 1, 0, 0, 0) == 0,
            "unflagged wake skips explicit private key");
    require(call(98, (long)&private_futex_target, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) == 1,
            "private requeue wakes on target");
    while (__atomic_load_n(&child_tid, __ATOMIC_ACQUIRE) != 0)
        call(98, (long)&child_tid, FUTEX_WAIT_PRIVATE, worker, 0, 0, 0);
    out("PRIVATE FUTEX REQUEUE KEY ISOLATION OK\n");
}

static int sigwait_spin_stop;

static long signal_exit_worker(long child)
{
    long delay[2] = {0, 20 * 1000 * 1000};
    require(call(101, (long)delay, 0, 0, 0, 0, 0) == 0, "delay before SIGTERM");
    require(call(129, child, 15, 0, 0, 0, 0) == 0, "signal child");
    while (!__atomic_load_n(&sigwait_spin_stop, __ATOMIC_ACQUIRE)) {}
    return 0;
}

/* asm-generic LP64 SIGCHLD siginfo_t fields, including the padding. */
struct child_siginfo {
    int signo, error, code, padding;
    int pid, uid, status, child_padding;
    long utime, stime;
    unsigned char tail[80];
};
_Static_assert(sizeof(struct child_siginfo) == 128, "siginfo size");

static void check_signal_wait(void)
{
    unsigned long sigchld = 1UL << 16;
    long zero[2] = {0, 0};
    long delay[2] = {0, 20 * 1000 * 1000};
    long bad[2] = {0, 1000 * 1000 * 1000};
    struct child_siginfo info = {0};
    int status = -1;

    require(call(135, 0, (long)&sigchld, 0, 8, 0, 0) == 0, "block SIGCHLD");
    require(call(137, (long)&sigchld, 1, (long)zero, 8, 0, 0) == -11,
            "zero timeout ignores unused info");
    require(call(137, (long)&sigchld, 0, (long)zero, 16, 0, 0) == -22,
            "signal set size");
    require(call(137, 0, 0, (long)zero, 8, 0, 0) == -14, "signal set fault");
    require(call(137, (long)&sigchld, 0, 1, 8, 0, 0) == -14, "signal timeout fault");
    require(call(137, (long)&sigchld, 0, (long)bad, 8, 0, 0) == -22, "invalid timespec");
    long before[2], after[2];
    require(call(113, 1, (long)before, 0, 0, 0, 0) == 0, "clock before signal wait");
    require(call(137, (long)&sigchld, 0, (long)delay, 8, 0, 0) == -11
                && delay[0] == 0 && delay[1] == 20 * 1000 * 1000,
            "relative wait expires without overwriting timeout");
    require(call(113, 1, (long)after, 0, 0, 0, 0) == 0, "clock after signal wait");
    require((after[0] - before[0]) * 1000 * 1000 * 1000 + after[1] - before[1] >= delay[1],
            "signal wait honored timeout");

    /* EOF happens after the child drops its inherited write end during exit. */
    int fds[2];
    require(call(59, (long)fds, 0, 0, 0, 0, 0) == 0, "exit barrier pipe");
    long pid = call(220, 17, 0, 0, 0, 0, 0);
    require(pid >= 0, "fork before wait");
    if (pid == 0)
        end_group(23);
    require(call(57, fds[1], 0, 0, 0, 0, 0) == 0, "close barrier writer");
    char byte;
    require(call(63, fds[0], (long)&byte, 1, 0, 0, 0) == 0, "observe child exit");
    require(call(57, fds[0], 0, 0, 0, 0, 0) == 0, "close barrier reader");
    require(call(137, (long)&sigchld, (long)&info, (long)zero, 8, 0, 0) == 17
                && info.signo == 17 && info.error == 0 && info.code == 1
                && info.pid == pid && info.uid == 0 && info.status == 23
                && info.padding == 0 && info.child_padding == 0,
            "queued SIGCHLD with LP64 siginfo");
    require(call(137, (long)&sigchld, 0, (long)zero, 8, 0, 0) == -11,
            "standard signal consumed once");
    require(call(260, pid, (long)&status, 0, 0, 0, 0) == pid && status == (23 << 8),
            "wait4 reaps after consuming SIGCHLD");

    pid = call(220, 17, 0, 0, 0, 0, 0);
    require(pid >= 0, "fork for parked waiter");
    if (pid == 0) {
        require(call(101, (long)delay, 0, 0, 0, 0, 0) == 0, "child delay");
        end_group(24);
    }
    require(call(137, (long)&sigchld, 1, 0, 8, 0, 0) == -14, "siginfo copyout fault");
    require(call(137, (long)&sigchld, 0, (long)zero, 8, 0, 0) == -11,
            "copyout fault consumes signal");
    require(call(260, pid, (long)&status, 0, 0, 0, 0) == pid && status == (24 << 8),
            "wait4 reaps after faulting siginfo copyout");
    /* SIGTERM ends the child during the scheduler's signal scan. The
       waiting parent must become runnable even if the sender only spins. */
    pid = call(220, 17, 0, 0, 0, 0, 0);
    require(pid >= 0, "fork for signal-driven exit");
    if (pid == 0) {
        long hold[2] = {5, 0};
        call(101, (long)hold, 0, 0, 0, 0, 0);
        end_group(25);
    }
    int ctid = 1;
    long worker = spawn_clone(signal_exit_worker, pid, THREAD_FLAGS,
                              (unsigned long)stacks[0], sizeof(stacks[0]), &ctid, 0, &ctid);
    require(worker > 0, "spawn signal sender");
    require(call(137, (long)&sigchld, (long)&info, 0, 8, 0, 0) == 17
                && info.pid == pid && info.code == 2 && info.status == 15,
            "SIGCHLD wakes waiter during fatal signal delivery");
    __atomic_store_n(&sigwait_spin_stop, 1, __ATOMIC_RELEASE);
    while (__atomic_load_n(&ctid, __ATOMIC_ACQUIRE) != 0)
        call(98, (long)&ctid, FUTEX_WAIT_PRIVATE, worker, 0, 0, 0);
    require(call(260, pid, (long)&status, 0, 0, 0, 0) == pid && status == 15,
            "wait4 reaps signal-dead child");
    require(call(135, 1, (long)&sigchld, 0, 8, 0, 0) == 0, "unblock SIGCHLD");
    out("SIGTIMEDWAIT ABI AND CHILD REAP OK\n");
}

static int rt_sig_active, rt33_ready, rt33_hits, rt33_tid, rt33_gate;

static void rt33_handler(int signal, const int *info, const void *context)
{
    int expected = __atomic_load_n(&rt_sig_active, __ATOMIC_ACQUIRE);
    require(signal == expected && info[0] == expected && info[1] == 0 && info[2] == -6
                && info[4] == main_pid && info[5] == 0 && context != 0,
            "RT signal frame carries SI_TKILL and sender");
    require(call(178, 0, 0, 0, 0, 0, 0) == __atomic_load_n(&rt33_tid, __ATOMIC_ACQUIRE),
            "RT handler runs in the target");
    __atomic_fetch_add(&rt33_hits, 1, __ATOMIC_RELEASE);
}

static long rt33_worker(long masked)
{
    int sig = __atomic_load_n(&rt_sig_active, __ATOMIC_ACQUIRE);
    unsigned long mask = 1UL << (sig - 1);
    if (masked)
        require(call(135, 0, (long)&mask, 0, 8, 0, 0) == 0, "mask RT signal");
    int tid = (int)call(178, 0, 0, 0, 0, 0, 0);
    __atomic_store_n(&rt33_tid, tid, __ATOMIC_RELEASE);
    __atomic_store_n(&rt33_ready, 1, __ATOMIC_RELEASE);
    call(98, (long)&rt33_ready, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0);
    long result = call(98, (long)&rt33_gate, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0);
    if (masked) {
        require(result == 0 && __atomic_load_n(&rt33_hits, __ATOMIC_ACQUIRE) == 0,
                "masked target keeps both directed signals pending");
        require(call(135, 1, (long)&mask, 0, 8, 0, 0) == 0, "unmask RT signal");
        require(__atomic_load_n(&rt33_hits, __ATOMIC_ACQUIRE) == 2, "both RT handlers returned");
    } else {
        require(result == -4 && __atomic_load_n(&rt33_hits, __ATOMIC_ACQUIRE) == 1,
                "RT signal interrupts the parked futex continuation with EINTR");
    }
    return 0;
}

static void check_directed_rt(int sig)
{
    __atomic_store_n(&rt_sig_active, sig, __ATOMIC_RELEASE);
    struct sig_act act = {(unsigned long)rt33_handler, 0x18000004, 0};
    require(call(134, sig, (long)&act, 0, 8, 0, 0) == 0, "install RT handler");
    for (int masked = 0; masked <= 1; ++masked) {
        int clear_tid = 1;
        __atomic_store_n(&rt33_ready, 0, __ATOMIC_RELEASE);
        __atomic_store_n(&rt33_hits, 0, __ATOMIC_RELEASE);
        long tid = spawn_clone(rt33_worker, masked, THREAD_FLAGS,
                               (unsigned long)stacks[0], sizeof(stacks[0]),
                               &clear_tid, 0, &clear_tid);
        require(tid > 0, "spawn RT receiver");
        while (!__atomic_load_n(&rt33_ready, __ATOMIC_ACQUIRE))
            call(98, (long)&rt33_ready, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0);
        call(124, 0, 0, 0, 0, 0, 0); /* Let the receiver finish parking. */
        require(call(130, tid, sig, 0, 0, 0, 0) == 0, "tkill RT signal");
        if (masked) {
            require(call(131, main_pid, tid, sig, 0, 0, 0) == 0, "tgkill RT signal");
            require(__atomic_load_n(&rt33_hits, __ATOMIC_ACQUIRE) == 0, "mask defers delivery");
            require(call(98, (long)&rt33_gate, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) == 1,
                    "masked waiter remains queued");
        }
        while (__atomic_load_n(&clear_tid, __ATOMIC_ACQUIRE) != 0)
            call(98, (long)&clear_tid, FUTEX_WAIT_PRIVATE, tid, 0, 0, 0);
    }
}

static void check_directed_rt33(void)
{
    check_directed_rt(32);
    out("DIRECTED RT32 SI_TKILL FIFO AND FUTEX EINTR OK\n");
    check_directed_rt(33);
    out("DIRECTED RT33 SI_TKILL FIFO AND FUTEX EINTR OK\n");
}

/* Linux UAPI private expedited commands for membarrier(2). */
#define MB_PRIVATE_EXPEDITED 8
#define MB_REGISTER_PRIVATE_EXPEDITED 16

static long membarrier_worker(long unused)
{
    (void)unused;
    require(call(283, MB_PRIVATE_EXPEDITED, 0, 0, 0, 0, 0) == 0,
            "sibling sees address-space membarrier registration");
    return 0;
}

static void check_membarrier(void)
{
    require(call(283, 0, 0, 0, 0, 0, 0) ==
                (1 | MB_PRIVATE_EXPEDITED | MB_REGISTER_PRIVATE_EXPEDITED),
            "membarrier query returns supported command bits");
    require(call(283, 1, 0, 0, 0, 0, 0) == 0,
            "membarrier global succeeds on single-hart kernel");
    require(call(283, MB_PRIVATE_EXPEDITED, 0, 0, 0, 0, 0) == -1,
            "private expedited requires registration");
    require(call(283, MB_REGISTER_PRIVATE_EXPEDITED, 1, 0, 0, 0, 0) == -22 &&
                call(283, 32, 0, 0, 0, 0, 0) == -22,
            "membarrier rejects flags and unsupported command");
    require(call(283, MB_PRIVATE_EXPEDITED, 0, 0, 0, 0, 0) == -1,
            "bad registration leaves state unchanged");
    require(call(283, MB_REGISTER_PRIVATE_EXPEDITED, 0, 0, 0, 0, 0) == 0 &&
                call(283, MB_PRIVATE_EXPEDITED, 0, -1, 0, 0, 0) == 0,
            "registered private expedited accepts a non-applicable cpu_id");

    int clear_tid = 1;
    long tid = spawn_clone(membarrier_worker, 0, THREAD_FLAGS, (unsigned long)stacks[0],
                           sizeof(stacks[0]), &clear_tid, 0, &clear_tid);
    require(tid > 0, "spawn registered membarrier sibling");
    while (__atomic_load_n(&clear_tid, __ATOMIC_ACQUIRE) != 0)
        call(98, (long)&clear_tid, FUTEX_WAIT_PRIVATE, tid, 0, 0, 0);

    long child = call(220, 17, 0, 0, 0, 0, 0);
    require(child >= 0, "fork membarrier caller");
    if (child == 0) {
        require(call(283, MB_PRIVATE_EXPEDITED, 0, 0, 0, 0, 0) == 0,
                "fork inherits membarrier registration");
        end_group(0);
    }
    int status = -1;
    require(call(260, child, (long)&status, 0, 0, 0, 0) == child && status == 0,
            "wait registered membarrier child");
    out("MEMBARRIER PRIVATE EXPEDITED THREAD AND FORK OK\n");
}

__attribute__((noreturn)) void _start(void)
{
    main_pid = call(172, 0, 0, 0, 0, 0, 0);
    require(main_pid > 0 && call(178, 0, 0, 0, 0, 0, 0) == main_pid, "main pid==tid");
    check_vm_smaps_readlink(main_pid);
    check_signal_wait();
    check_private_futex_requeue();
    check_directed_rt33();
    check_membarrier();

    struct sig_act act = { (unsigned long)sigint_handler, 0, 0 };
    require(call(134, 2, (long)&act, 0, 8, 0, 0) == 0, "install shared sigaction");
    require(call(59, (long)pipe_fds, 0, 0, 0, 0, 0) == 0, "pipe2");

    /* Worker 1 via clone(2) with musl-compatible flags including CLONE_DETACHED. */
    int ctid1 = -1;
    unsigned long tls1 = 0x123456789abc0010UL;
    long t1 = spawn_clone(worker1, (long)tls1, THREAD_FLAGS | CLONE_DETACHED,
                          (unsigned long)stacks[0], sizeof(stacks[0]),
                          (int *)&worker1_tid, tls1, &ctid1);
    require(t1 > 0 && t1 == worker1_tid, "clone(2) thread tid");
    while (__atomic_load_n(&ctid1, __ATOMIC_ACQUIRE) != 0) {
        call(98, (long)&ctid1, FUTEX_WAIT_PRIVATE, (int)t1, 0, 0, 0);
    }
    require(worker1_done == 42, "worker1 shared memory visibility");
    unsigned long main_mask = 0;
    require(call(135, 0, 0, (long)&main_mask, 8, 0, 0) == 0 && (main_mask & (1UL << 12)) == 0,
            "main sigmask isolated from worker1");
    char buf = 0;
    require(call(63, pipe_fds[0], (long)&buf, 1, 0, 0, 0) == 1 && buf == 'T', "shared pipe read");
    require(call(260, -1, 0, 1, 0, 0, 0) == -10, "thread exit produces no waitable child");

    /* Worker 2 via clone3(2). */
    int ctid2 = 1;
    unsigned long tls2 = 0x2233445566778890UL;
    struct clone_args args = {0};
    args.flags = THREAD_FLAGS;
    args.parent_tid = (unsigned long)&worker2_tid;
    args.child_tid = (unsigned long)&ctid2;
    args.tls = tls2;
    long t2 = spawn_clone3(worker2, (long)tls2, &args,
                           (unsigned long)stacks[1], sizeof(stacks[1]));
    require(t2 > 0 && t2 == worker2_tid, "clone3(2) thread tid");
    while (__atomic_load_n(&ctid2, __ATOMIC_ACQUIRE) != 0) {
        call(98, (long)&ctid2, FUTEX_WAIT_PRIVATE, (int)t2, 0, 0, 0);
    }
    require(worker2_sp_observed >= (unsigned long)stacks[1] &&
            worker2_sp_observed < (unsigned long)stacks[1] + sizeof(stacks[1]),
            "clone3 stack window");
    require(call(131, main_pid, t2, 0, 0, 0, 0) == -3, "tgkill ESRCH after thread exit");

    /* 3 concurrent threads + futex barrier + tgkill + worker fork. */
    int ctids[3] = {1, 1, 1}, tids[3] = {0, 0, 0};
    for (int i = 0; i < 3; ++i) {
        tids[i] = (int)spawn_clone(barrier_worker, i, THREAD_FLAGS,
                                   (unsigned long)stacks[2 + i], sizeof(stacks[2 + i]),
                                   &ctids[i], 0, &ctids[i]);
        require(tids[i] > 0, "spawn barrier thread");
        require(call(131, main_pid, tids[i], 0, 0, 0, 0) == 0, "tgkill sig 0 on live thread");
    }
    require(call(131, main_pid, -1, 0, 0, 0, 0) == -22, "tgkill invalid tid");
    while (__atomic_load_n(&barrier_count, __ATOMIC_ACQUIRE) < 3) {
        int cur = barrier_count;
        if (cur < 3) {
            call(98, (long)&barrier_count, FUTEX_WAIT_PRIVATE, cur, 0, 0, 0);
        }
    }
    __atomic_store_n(&barrier_go, 1, __ATOMIC_RELEASE);
    call(98, (long)&barrier_go, FUTEX_WAKE_PRIVATE, 3, 0, 0, 0);
    for (int i = 0; i < 3; ++i) {
        while (__atomic_load_n(&ctids[i], __ATOMIC_ACQUIRE) != 0) {
            call(98, (long)&ctids[i], FUTEX_WAIT_PRIVATE, tids[i], 0, 0, 0);
        }
    }
    require(worker_fork_ok == 1, "worker fork verified");

    /* Negative clone/clone3 validation checks. */
    require(call(220, CLONE_VM | 17, (long)&stacks[0][4096], 0, 0, 0, 0) == -22,
            "clone CLONE_VM without CLONE_THREAD");
    require(call(220, THREAD_FLAGS, 0, 0, 0, 0, 0) == -22, "clone thread zero stack");
    require(call(220, THREAD_FLAGS, (long)&stacks[0][4096], 1, 0, 0, 0) == -14,
            "clone thread unwritable ptid");
    struct clone_args bad3 = {0};
    bad3.flags = THREAD_FLAGS | CLONE_DETACHED;
    bad3.stack = (unsigned long)stacks[0];
    bad3.stack_size = sizeof(stacks[0]);
    require(call(435, (long)&bad3, sizeof(bad3), 0, 0, 0, 0) == -22, "clone3 CLONE_DETACHED");
    bad3.flags = CLONE_VM;
    bad3.exit_signal = 17;
    bad3.stack = 0;
    bad3.stack_size = 0;
    require(call(435, (long)&bad3, sizeof(bad3), 0, 0, 0, 0) == -38, "clone3 non-thread CLONE_VM ENOSYS");

    /* Pure-CPU preemptive timeslice check (neither thread invokes sched_yield while spinning). */
    __atomic_store_n(&preempt_ticks, 0, __ATOMIC_RELEASE);
    __atomic_store_n(&preempt_stop, 0, __ATOMIC_RELEASE);
    int ctid_preempt = 1;
    long tp = spawn_clone(preempt_worker, 0, THREAD_FLAGS,
                          (unsigned long)stacks[0], sizeof(stacks[0]),
                          &ctid_preempt, 0, &ctid_preempt);
    require(tp > 0, "spawn preempt worker");
    while (__atomic_load_n(&preempt_ticks, __ATOMIC_ACQUIRE) == 0) {
        /* Intentionally pure CPU spin to require timer slice preemption. */
    }
    __atomic_store_n(&preempt_stop, 1, __ATOMIC_RELEASE);
    while (__atomic_load_n(&ctid_preempt, __ATOMIC_ACQUIRE) != 0) {
        call(98, (long)&ctid_preempt, FUTEX_WAIT_PRIVATE, (int)tp, 0, 0, 0);
    }

    /* Final worker calls exit_group(0) while main is parked on futex. */
    int ctid_last = 1;
    require(spawn_clone(exit_group_worker, 0, THREAD_FLAGS,
                        (unsigned long)stacks[0], sizeof(stacks[0]),
                        &ctid_last, 0, &ctid_last) > 0,
            "spawn exit_group worker");
    call(98, (long)&exit_group_waiter, FUTEX_WAIT_PRIVATE, 1, 0, 0, 0);
    end_group(98);
}
