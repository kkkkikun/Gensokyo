/* Freestanding LoongArch64 LP64S user-elf initrd probe.
 * Exercises static ELF startup stack/argv, write, writev, getpid/getppid,
 * uname (checking machine == "loongarch64"), brk, gettimeofday, clock_gettime,
 * nanosleep, anonymous mmap/mprotect/munmap, pipe2, clone(SIGCHLD), readv,
 * wait4, statx (291) positive/negative paths, and exit_group.
 */
typedef unsigned long word;
typedef unsigned int u32;
typedef unsigned short u16;

static long sys6(long n, long x0, long x1, long x2, long x3, long x4, long x5) {
    register long a0 __asm__("$a0") = x0;
    register long a1 __asm__("$a1") = x1;
    register long a2 __asm__("$a2") = x2;
    register long a3 __asm__("$a3") = x3;
    register long a4 __asm__("$a4") = x4;
    register long a5 __asm__("$a5") = x5;
    register long a7 __asm__("$a7") = n;
    __asm__ volatile("syscall 0"
                     : "+r"(a0)
                     : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a5), "r"(a7)
                     : "memory");
    return a0;
}

static long sys3(long n, long x0, long x1, long x2) {
    return sys6(n, x0, x1, x2, 0, 0, 0);
}

static void out(const char *s) {
    long n = 0;
    while (s[n]) ++n;
    sys3(64, 1, (long)s, n);
}

__attribute__((noreturn)) static void end(long code) {
    sys3(94, code, 0, 0);
    for (;;) {}
}

static void require(int ok, const char *msg) {
    if (!ok) {
        out("LA64_INITRD_FAIL ");
        out(msg);
        out("\n");
        end(99);
    }
}

static int streq(const char *a, const char *b) {
    while (*a && *a == *b) {
        ++a;
        ++b;
    }
    return *a == *b;
}

struct vec {
    void *base;
    word len;
};

struct utsname {
    char sysname[65];
    char nodename[65];
    char release[65];
    char version[65];
    char machine[65];
    char domainname[65];
};

struct timespec_raw {
    long sec;
    long nsec;
};

__asm__(
    ".section .text\n"
    ".balign 4\n"
    ".globl _start\n"
    "_start:\n"
    "  move $a0, $sp\n"
    "  b la_main\n"
);

__attribute__((noreturn)) void la_main(long *sp) {
    /* 1. Startup block alignment, argc=1, argv[0]="init". */
    require((((word)sp) & 15UL) == 0, "sp-align");
    require(sp[0] == 1, "argc");
    const char *argv0 = (const char *)sp[1];
    require(argv0 != 0 && streq(argv0, "init"), "argv0");

    /* 2. write / writev */
    struct vec wv[2] = {{"LA64_", 5}, {"WRITEV_OK\n", 10}};
    require(sys3(66, 1, (long)wv, 2) == 15, "writev");

    /* 3. uname & identities */
    struct utsname uts;
    require(sys3(160, (long)&uts, 0, 0) == 0, "uname");
    require(streq(uts.sysname, "Gensokyo"), "sysname");
    require(streq(uts.machine, "loongarch64"), "machine");
    require(sys3(172, 0, 0, 0) > 0, "getpid");
    require(sys3(173, 0, 0, 0) >= 0, "getppid");

    /* 4. brk grow / RW / shrink */
    long base = sys3(214, 0, 0, 0);
    require(base >= 0x2000, "brk-query");
    long grown = sys3(214, base + 4096, 0, 0);
    require(grown == base + 4096, "brk-grow");
    volatile unsigned char *heap = (volatile unsigned char *)base;
    require(heap[0] == 0 && heap[4095] == 0, "brk-zero");
    heap[123] = 0x5c;
    require(heap[123] == 0x5c, "brk-rw");
    require(sys3(214, base, 0, 0) == base, "brk-shrink");

    /* 5. clock_gettime + nanosleep + gettimeofday monotonicity */
    struct timespec_raw t0 = {0, 0}, t1 = {0, 0}, req = {0, 2000000};
    long tv[2] = {0, 0};
    require(sys3(169, (long)tv, 0, 0) == 0, "gettimeofday");
    require(sys3(113, 1, (long)&t0, 0) == 0, "clock-before");
    require(sys3(101, (long)&req, 0, 0) == 0, "nanosleep");
    require(sys3(113, 1, (long)&t1, 0) == 0, "clock-after");
    long dt_ns = (t1.sec - t0.sec) * 1000000000L + (t1.nsec - t0.nsec);
    require(dt_ns >= 2000000L, "clock-delta");

    /* 6. anonymous mmap / mprotect / munmap */
    long mapped = sys6(222, 0, 4096, 3 /* RW */, 0x22 /* PRIVATE|ANON */, -1, 0);
    require(mapped >= 0x10000000L, "mmap");
    volatile unsigned char *mp = (volatile unsigned char *)mapped;
    mp[0] = 0x37;
    require(mp[0] == 0x37, "mmap-rw");
    require(sys3(226, mapped, 4096, 1 /* PROT_READ */) == 0, "mprotect-ro");
    require(mp[0] == 0x37, "mprotect-read");
    require(sys3(215, mapped, 4096, 0) == 0, "munmap");

    /* 7. pipe2 + clone(SIGCHLD) + readv scatter + wait4 */
    int pfd[2] = {-1, -1};
    require(sys3(59, (long)pfd, 0, 0) == 0, "pipe2");
    long pid = sys6(220, 17 /* SIGCHLD */, 0, 0, 0, 0, 0);
    require(pid >= 0, "clone");
    if (pid == 0) {
        sys3(57, pfd[0], 0, 0);
        require(sys3(64, pfd[1], (long)"ABCDE", 5) == 5, "child-write");
        sys3(57, pfd[1], 0, 0);
        end(42);
    }
    sys3(57, pfd[1], 0, 0);
    char b0[2] = {0, 0}, b1[4] = {0, 0, 0, 0};
    struct vec rv[2] = {{b0, 2}, {b1, 3}};
    require(sys3(65, pfd[0], (long)rv, 2) == 5, "parent-readv");
    require(b0[0] == 'A' && b0[1] == 'B' && b1[0] == 'C' && b1[1] == 'D' && b1[2] == 'E',
            "readv-bytes");
    u32 wstatus = 0;
    require(sys6(260, pid, (long)&wstatus, 0, 0, 0, 0) == pid, "wait4");
    require((int)((wstatus >> 8) & 0xff) == 42, "child-exit-status");
    sys3(57, pfd[0], 0, 0);

    /* 8. SYS_statx (291) positive root/fd paths and negative flag/mask/bad-fd/fault paths. */
    struct {
        u32 stx_mask;
        u32 stx_blksize;
        word stx_attributes;
        u32 stx_nlink;
        u32 stx_uid;
        u32 stx_gid;
        u16 stx_mode;
        u16 spare0;
        word stx_ino;
        word stx_size;
        word stx_blocks;
        word stx_attributes_mask;
        long atime_sec;
        u32 atime_nsec;
        int atime_res;
        long btime_sec;
        u32 btime_nsec;
        int btime_res;
        long ctime_sec;
        u32 ctime_nsec;
        int ctime_res;
        long mtime_sec;
        u32 mtime_nsec;
        int mtime_res;
        u32 rdev_major;
        u32 rdev_minor;
        u32 dev_major;
        u32 dev_minor;
        word mnt_id;
        word spare2;
        word spare3[12];
    } stx;
    require(sizeof(stx) == 256, "statx-size");
    require(
        sys6(291, 1, (long)"", 0x1000 /* AT_EMPTY_PATH */, 0x77, (long)&stx, 0) == 0,
        "statx-stdout"
    );
    require(stx.stx_mask == 0x7ff && stx.stx_blksize == 4096, "statx-stdout-mask");
    require(
        (stx.stx_mode & 0170000) == 0020000 && stx.stx_ino == 1 && stx.stx_nlink == 1,
        "statx-stdout-chr"
    );
    require(stx.spare0 == 0 && stx.mnt_id == 0 && stx.spare2 == 0, "statx-spare-zero");
    for (int i = 0; i < 12; ++i) {
        require(stx.spare3[i] == 0, "statx-spare3-zero");
    }
    require(sys3(59, (long)pfd, 0, 0) == 0, "pipe2-statx");
    require(sys6(291, pfd[0], (long)"", 0x1000, 0x7ff, (long)&stx, 0) == 0, "statx-pipe");
    require((stx.stx_mode & 0170000) == 0010000 && stx.stx_nlink == 1, "statx-pipe-fifo");
    sys3(57, pfd[0], 0, 0);
    sys3(57, pfd[1], 0, 0);
    require(sys6(291, -100, (long)"/", 0, 0x7ff, (long)&stx, 0) == -19, "statx-initrd-enodev");
    require(sys6(291, 1, (long)"", 0, 0x7ff, (long)&stx, 0) == -2, "statx-empty-noflag");
    require(sys6(291, -100, (long)"/", 0x6000, 0x7ff, (long)&stx, 0) == -22, "statx-bad-sync");
    require(sys6(291, -100, (long)"/", 1, 0x7ff, (long)&stx, 0) == -22, "statx-bad-flag");
    require(sys6(291, -100, (long)"/", 0, 0x80000000L, (long)&stx, 0) == -22, "statx-reserved");
    require(sys6(291, 1, (long)"", 0x1000, 0x7ff, 0, 0) == -14, "statx-null-buf");
    require(sys6(291, 999, (long)"", 0x1000, 0x7ff, (long)&stx, 0) == -9, "statx-ebadf");

    out("LA64_INITRD_OK\n");
    end(0);
}
