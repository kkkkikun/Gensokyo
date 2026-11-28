/* Focused raw-ABI compatibility probe: AT_EMPTY_PATH, /proc/meminfo, signals, sched_getaffinity, ioctl. */
typedef unsigned long word;
typedef unsigned int u32;
struct kernel_sigaction {
    word handler;
    word flags;
    word mask;
};
_Static_assert(sizeof(struct kernel_sigaction) == 24, "RV64 kernel sigaction layout");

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
        out("ABI FAIL ");
        out(msg);
        out("\n");
        end(99);
    }
}

static void unsupported_handler(int signal) {
    (void)signal;
    require(0,"unexpected handler delivery");
}

static int eq_bytes(const unsigned char *a, const unsigned char *b, int n) {
    for (int i = 0; i < n; ++i) {
        if (a[i] != b[i]) {
            return 0;
        }
    }
    return 1;
}

static int contains(const char *haystack, int len, const char *needle) {
    int nlen = 0;
    while (needle[nlen]) {
        ++nlen;
    }
    if (nlen == 0) {
        return 1;
    }
    for (int i = 0; i + nlen <= len; ++i) {
        int ok = 1;
        for (int j = 0; j < nlen; ++j) {
            if (haystack[i + j] != needle[j]) {
                ok = 0;
                break;
            }
        }
        if (ok) {
            return 1;
        }
    }
    return 0;
}

static word le64(const unsigned char *p) {
    word v = 0;
    for (int i = 7; i >= 0; --i) {
        v = (v << 8) | p[i];
    }
    return v;
}

__attribute__((noreturn)) void _start(void) {
    unsigned char st_f[128], st_at[128], cwd_named[128], cwd_empty[128];
    long fd = call(56, -100, (long)"/sample.bin", 0, 0);
    require(fd >= 3, "open /sample.bin");
    require(call(80, fd, (long)st_f, 0, 0) == 0, "fstat /sample.bin");
    require(call(79, fd, (long)"", (long)st_at, 0x1000) == 0, "newfstatat AT_EMPTY_PATH reg");
    require(eq_bytes(st_f, st_at, 128), "AT_EMPTY_PATH reg equals fstat");
    require(call(79, fd, (long)"", (long)st_at, 0) == -2, "empty path without AT_EMPTY_PATH");
    require(call(79, fd, (long)"", (long)st_at, 0x2000) == -22, "bad fstatat flags");
    require(call(79, -1, (long)"", (long)st_at, 0x1000) == -9, "bad dirfd AT_EMPTY_PATH");
    require(call(79, fd, 0x80200000L, (long)st_at, 0x1000) == -14, "bad pathname ptr");
    require(call(79, fd, (long)"", 1, 0x1000) == -14, "bad stat buf ptr");
    require(call(79, -100, (long)"/musl/basic", (long)cwd_named, 0) == 0, "stat cwd named");
    require(call(79, -100, (long)"", (long)cwd_empty, 0x1000) == 0, "AT_FDCWD empty path");
    require(eq_bytes(cwd_named, cwd_empty, 128), "AT_FDCWD empty matches cwd");
    require(call(80, 1, (long)st_f, 0, 0) == 0 && call(79, 1, (long)"", (long)st_at, 0x1000) == 0, "stdout AT_EMPTY_PATH");
    require(eq_bytes(st_f, st_at, 128), "stdout empty equals fstat");
    int p[2];
    require(call(59, (long)p, 0, 0, 0) == 0, "pipe");
    require(call(80, p[0], (long)st_f, 0, 0) == 0 && call(79, p[0], (long)"", (long)st_at, 0x1000) == 0, "pipe AT_EMPTY_PATH");
    require(eq_bytes(st_f, st_at, 128), "pipe empty equals fstat");
    require(call(57, p[0], 0, 0, 0) == 0 && call(57, p[1], 0, 0, 0) == 0, "close pipe");
    require(call(57, fd, 0, 0, 0) == 0, "close sample");
    out("ABI AT_EMPTY_PATH OK\n");

    long pfd = call(56, -100, (long)"/proc/meminfo", 0, 0);
    require(pfd >= 3, "open /proc/meminfo");
    require(call(79, pfd, (long)"", (long)st_f, 0x1000) == 0, "stat /proc/meminfo");
    word meminfo_size = le64(st_f + 48);
    char mbuf[512];
    long n = call(63, pfd, (long)mbuf, sizeof(mbuf) - 1, 0);
    require(n > 0 && (word)n == meminfo_size, "read /proc/meminfo size matches stat");
    require(call(63, pfd, (long)mbuf, 16, 0) == 0, "meminfo EOF");
    require(contains(mbuf, (int)n, "MemTotal:") && contains(mbuf, (int)n, "MemFree:") && contains(mbuf, (int)n, "MemAvailable:"), "meminfo keys");
    require(call(57, pfd, 0, 0, 0) == 0, "close meminfo");
    require(call(56, -100, (long)"/proc/meminfo", 1, 0) == -30, "meminfo O_WRONLY EROFS");
    require(call(56, -100, (long)"/proc/new", 0x41, 0644) == -30, "proc O_CREAT EROFS");
    require(call(34, -100, (long)"/proc", 0755, 0) == -30, "mkdir /proc EROFS");
    require(call(34, -100, (long)"/proc/sub", 0755, 0) == -30, "mkdir /proc/sub EROFS");
    require(call(35, -100, (long)"/proc/meminfo", 0, 0) == -30, "unlink meminfo EROFS");
    require(call(48, -100, (long)"/proc/meminfo", 2, 0) == -30, "faccessat W_OK EROFS");
    require(call(48, -100, (long)"/proc/meminfo", 4, 0) == 0, "faccessat R_OK");
    require(call(56, -100, (long)"/proc/missing", 0, 0) == -2, "proc missing ENOENT");
    require(call(56, -100, (long)"/proc/meminfo/..", 0, 0) == -20, "proc meminfo dotdot ENOTDIR");
    long s2 = call(56, -100, (long)"/proc/../sample.bin", 0, 0);
    require(s2 >= 3 && call(57, s2, 0, 0, 0) == 0, "proc dotdot escapes cleanly");
    long pdir = call(56, -100, (long)"/proc", 0x10000, 0);
    require(pdir >= 3, "open /proc dir");
    unsigned char dbuf[256];
    long dlen = call(61, pdir, (long)dbuf, sizeof(dbuf), 0);
    require(dlen > 0 && contains((const char *)dbuf, (int)dlen, "meminfo"), "getdents /proc has meminfo");
    require(call(57, pdir, 0, 0, 0) == 0, "close /proc dir");
    require(call(49, (long)"/proc", 0, 0, 0) == 0, "chdir /proc");
    long rel_mem = call(56, -100, (long)"meminfo", 0, 0);
    require(rel_mem >= 3 && call(57, rel_mem, 0, 0, 0) == 0, "relative open meminfo");
    require(call(49, (long)"/musl/basic", 0, 0, 0) == 0, "chdir back");
    out("ABI proc meminfo OK\n");

    unsigned char winsz[16];
    require(call(59, (long)p, 0, 0, 0) == 0, "pipe for ioctl");
    require(call(29, 1, 0x5413, (long)winsz, 0) == -25, "stdout ioctl ENOTTY");
    require(call(29, p[0], 0x5401, 0, 0) == -25, "pipe ioctl ENOTTY");
    require(call(29, -1, 0x5413, 0, 0) == -9, "badfd ioctl EBADF");
    require(call(57, p[0], 0, 0, 0) == 0 && call(57, p[1], 0, 0, 0) == 0, "close ioctl pipe");

    word aff[2] = {0, 0x55};
    long pid = call(172, 0, 0, 0, 0);
    require(call(123, 0, 4, (long)aff, 0) == -22, "sched_getaffinity short len");
    require(call(123, 0, 12, (long)aff, 0) == -22, "sched_getaffinity unaligned len");
    require(call(123, 999999, 8, (long)aff, 0) == -3, "sched_getaffinity missing pid");
    require(call(123, -1, 8, (long)aff, 0) == -3, "sched_getaffinity negative pid");
    require(call(123, 0, 8, 1, 0) == -14, "sched_getaffinity bad buf");
    require(call(123, 0, 16, (long)aff, 0) == 8 && aff[0] == 1, "sched_getaffinity self");
    aff[0] = 0;
    require(call(123, pid, 8, (long)aff, 0) == 8 && aff[0] == 1, "sched_getaffinity explicit pid");
    out("ABI ioctl and sched_getaffinity OK\n");

    word mask_in = (1UL << 12) | (1UL << 8) | (1UL << 18);
    word mask_old = 99;
    require(call(135, 0, (long)&mask_in, (long)&mask_old, 4) == -22, "sigprocmask bad size");
    require(call(135, 99, (long)&mask_in, (long)&mask_old, 8) == -22, "sigprocmask bad how");
    require(call(135, 0, 1, (long)&mask_old, 8) == -14 && mask_old == 99, "sigprocmask bad set ptr");
    require(call(135, 0, (long)&mask_in, 1, 8) == -14, "sigprocmask bad oldset ptr");
    require(call(135, 999, 0, (long)&mask_old, 8) == 0 && mask_old == 0, "sigprocmask null set ignores how");
    require(call(135, 0, (long)&mask_in, (long)&mask_old, 8) == 0 && mask_old == 0, "sigprocmask block");
    mask_old = 0;
    require(call(135, 0, 0, (long)&mask_old, 8) == 0 && mask_old == (1UL << 12), "sigprocmask strips KILL/STOP");
    word zero = 0;
    require(call(135, 2, (long)&zero, (long)&mask_old, 8) == 0 && mask_old == (1UL << 12), "sigprocmask clear");

    struct kernel_sigaction act, old;
    act.handler = 1;
    act.flags = 0x10000000UL;
    act.mask = (1UL << 1) | (1UL << 8);
    require(call(134, 0, (long)&act, 0, 8) == -22, "sigaction sig 0");
    require(call(134, 65, (long)&act, 0, 8) == -22, "sigaction sig 65");
    require(call(134, 13, (long)&act, 0, 4) == -22, "sigaction bad size");
    require(call(134, 13, 1, (long)&old, 8) == -14, "sigaction bad act ptr");
    require(call(134, 13, (long)&act, 1, 8) == -14, "sigaction bad oldact ptr");
    require(call(134, 9, (long)&act, 0, 8) == -22 && call(134, 19, (long)&act, 0, 8) == -22, "sigaction KILL/STOP write refused");
    require(call(134, 9, 0, (long)&old, 8) == 0 && old.handler == 0, "sigaction KILL read allowed");
    require(call(134, 13, (long)&act, (long)&old, 8) == 0 && old.handler == 0, "sigaction install SIG_IGN");

    require(call(59, (long)p, 0, 0, 0) == 0 && call(57, p[0], 0, 0, 0) == 0, "broken pipe for fork");
    int status = 0;
    long child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork ign child");
    if (child == 0) {
        struct kernel_sigaction inherited;
        require(call(134, 13, 0, (long)&inherited, 8) == 0, "child reads sigaction");
        require(inherited.handler == 1 && inherited.flags == 0x10000000UL && inherited.mask == (1UL << 1), "inherited SIG_IGN and stripped mask");
        require(call(64, p[1], (long)"x", 1, 0) == -32, "SIG_IGN returns EPIPE");
        end(11);
    }
    require(call(260, child, (long)&status, 0, 0) == child && status == (11 << 8), "wait ign child");

    child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork masked child");
    if (child == 0) {
        struct kernel_sigaction dfl = {0, 0, 0};
        word blk = 1UL << 12;
        require(call(134, 13, (long)&dfl, 0, 8) == 0, "child restores DFL");
        require(call(135, 0, (long)&blk, 0, 8) == 0, "child blocks SIGPIPE");
        require(call(64, p[1], (long)"x", 1, 0) == -32, "blocked SIGPIPE returns EPIPE");
        end(12);
    }
    require(call(260, child, (long)&status, 0, 0) == child && status == (12 << 8), "wait masked child");

    child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork default child");
    if (child == 0) {
        struct kernel_sigaction dfl = {0, 0, 0};
        require(call(134, 13, (long)&dfl, 0, 8) == 0, "child restores DFL for kill");
        call(64, p[1], (long)"x", 1, 0);
        require(0, "DFL unblocked SIGPIPE must terminate");
    }
    require(call(260, child, (long)&status, 0, 0) == child && status == 13, "wait default SIGPIPE child");
    for(int discard=0;discard<2;++discard){
        child=call(220,17,0,0,0);
        require(child>=0,"fork pending SIGPIPE child");
        if(child==0){
            struct kernel_sigaction dfl={0,0,0},ign={1,0,0};
            word blk=1UL<<12;
            require(call(134,13,(long)&dfl,0,8)==0 && call(135,0,(long)&blk,0,8)==0,"queue setup");
            require(call(64,p[1],(long)"x",1,0)==-32,"masked write queues SIGPIPE");
            if(discard){
                require(call(134,13,(long)&ign,0,8)==0 && call(134,13,(long)&dfl,0,8)==0,"IGN discards pending");
            }
            call(135,1,(long)&blk,0,8);
            require(discard,"unblocked default SIGPIPE must terminate before return");
            end(14);
        }
        require(call(260,child,(long)&status,0,0)==child && status==(discard?(14<<8):13),"pending default/ignore wait status");
    }
    child=call(220,17,0,0,0);
    require(child>=0,"fork unsupported caught SIGTERM");
    if(child==0){
        // Caught SIGPIPE is now delivered on real signal frames; SIGTERM still
        // lacks caught handler delivery and must reject -EOPNOTSUPP explicitly
        // rather than falling back to default fatal termination.
        struct kernel_sigaction caught={(word)unsupported_handler,0,0},ign={1,0,0};
        word blk=1UL<<14;
        long me=call(172,0,0,0,0);
        require(call(135,0,(long)&blk,0,8)==0,"block pending caught signal");
        require(call(129,me,15,0,0)==0,"queue blocked default SIGTERM");
        require(call(134,15,(long)&caught,0,8)==0,"register caught action");
        require(call(129,me,15,0,0)==-95,"caught delivery explicitly unsupported");
        require(call(135,1,(long)&blk,0,8)==-95,"unmask cannot pretend caught delivery");
        require(call(134,15,(long)&ign,0,8)==0,"clear unsupported pending");
        require(call(135,1,(long)&blk,0,8)==0,"unmask after discard");
        end(16);
    }
    require(call(260,child,(long)&status,0,0)==child && status==(16<<8),"caught action not silently fatal");
    require(call(57, p[1], 0, 0, 0) == 0, "close broken writer");
    require(call(134, 13, 0, (long)&old, 8) == 0 && old.handler == 1, "parent SIG_IGN preserved");
    out("ABI signals and fork isolation OK\n");

    word ts0[2], ts1[2];
    require(call(113, 99, (long)ts0, 0, 0) == -22, "clock_gettime bad clock");
    require(call(113, 1, 1, 0, 0) == -14, "clock_gettime bad ptr");
    require(call(113, 1, (long)ts0, 0, 0) == 0 && call(113, 0, (long)ts1, 0, 0) == 0, "clock_gettime mono/real");
    require(ts0[1] < 1000000000UL && ts1[1] < 1000000000UL && ts1[0] >= ts0[0], "clock_gettime range");

    const word nofile_capacity = 256;
    word rlim[2], rset[2];
    require(call(261, 0, 99, 0, (long)rlim) == -22, "prlimit64 bad res");
    require(call(261, 999999, 7, 0, (long)rlim) == -3, "prlimit64 bad pid");
    require(call(261, 0, 7, 0, 1) == -14, "prlimit64 bad old ptr");
    require(call(261, 0, 7, 0, (long)rlim) == 0 && rlim[0] == nofile_capacity && rlim[1] == nofile_capacity, "prlimit64 NOFILE");
    require(call(261, 0, 3, 0, (long)rlim) == 0 && rlim[0] == 65536 && rlim[1] == 65536, "prlimit64 STACK");
    rset[0] = 200; rset[1] = 100;
    require(call(261, 0, 7, (long)rset, 0) == -22, "prlimit64 cur>max EINVAL");
    rset[0] = nofile_capacity + 1; rset[1] = nofile_capacity + 1;
    require(call(261, 0, 7, (long)rset, 0) == -1, "prlimit64 raise rejected EPERM");
    rset[0] = nofile_capacity; rset[1] = nofile_capacity;
    require(call(261, 0, 7, (long)rset, (long)rlim) == 0 && rlim[0] == nofile_capacity && rlim[1] == nofile_capacity, "prlimit64 unchanged allowed");

    long tmpd = call(34, -100, (long)"/tmp/abi_sub", 0755, 0);
    require(tmpd == 0, "mkdir under root /tmp");
    long tf = call(56, -100, (long)"/tmp/abi_sub/data", 0xc2, 0600);
    require(tf >= 3 && call(64, tf, (long)"tmp", 3, 0) == 3 && call(57, tf, 0, 0, 0) == 0, "file in /tmp");
    require(call(35, -100, (long)"/tmp/abi_sub/data", 0, 0) == 0 && call(35, -100, (long)"/tmp/abi_sub", 0x200, 0) == 0, "cleanup /tmp");

    register long a0 asm("a0"); register long a1 asm("a1"); register long a2 asm("a2");
    register long a3 asm("a3"); register long a4 asm("a4"); register long a7 asm("a7");
    u32 ptid = 0, ctid = 0;
    a0 = 0x100; a1 = 0; a2 = 0; a3 = 0; a4 = 0; a7 = 220;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7) : "memory");
    require(a0 == -22, "clone CLONE_VM refused");
    a0 = 0x01300011L; a1 = 0; a2 = (long)&ptid; a3 = 0; a4 = 1; a7 = 220;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7) : "memory");
    require(a0 == -14, "clone bad ctid rolls back");
    a0 = 0x01300011L; a1 = 0; a2 = (long)&ptid; a3 = 0; a4 = (long)&ctid; a7 = 220;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7) : "memory");
    long tid_child = a0;
    require(tid_child >= 0, "clone TID flags");
    if (tid_child == 0) {
        long my = call(172, 0, 0, 0, 0);
        require((long)ctid == my, "child received ctid");
        end(15);
    }
    require((long)ptid == tid_child && ctid == 0, "parent ptid set and ctid isolated");
    require(call(260, tid_child, (long)&status, 0, 0) == tid_child && status == (15 << 8), "wait tid child");
    out("ABI clock_gettime, /tmp, prlimit64 and clone TIDs OK\nABI PROBE COMPLETE\n");
    end(0);
}
