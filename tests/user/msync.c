/* Original raw ABI probe for msync on canonical RAM-backed mappings. */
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
        out("MSYNC FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static long sync_range(long base, long length, long flags)
{
    return call(227, base, length, flags, 0, 0, 0);
}

static void expect_fd_byte(long fd, long offset, char expected)
{
    char byte = 0;
    require(call(67, fd, (long)&byte, 1, offset, 0, 0) == 1 && byte == expected,
            "backing file bytes");
}

/* Linux LP64 sysinfo. The probe uses raw syscalls on both architectures. */
struct system_info {
    long uptime;
    unsigned long loads[3];
    unsigned long totalram, freeram, sharedram, bufferram, totalswap, freeswap;
    unsigned short procs, pad;
    unsigned long totalhigh, freehigh;
    unsigned int mem_unit;
};
_Static_assert(sizeof(struct system_info) == 112, "LP64 sysinfo ABI");

static void get_info(struct system_info *info)
{
    long result = call(179, (long)info, 0, 0, 0, 0, 0);
    if (result == -38) {
        out("SYSINFO ENOSYS\n");
    }
    require(result == 0, "sysinfo call");
}

__attribute__((noreturn)) void _start(void)
{
    const long page = 4096;
    const char *name = "/tmp/msync-file";
    struct system_info before, current;
    get_info(&before);
    require(before.totalram > before.freeram && before.freeram > 0 && before.mem_unit == 1,
            "sysinfo memory and unit");
    require(before.procs == 1 && before.uptime >= 0 && before.totalswap == 0 && before.freeswap == 0,
            "sysinfo process count, uptime and swap");
    require(call(179, 1, 0, 0, 0, 0, 0) == -14, "sysinfo invalid user buffer");
    long fd = call(56, -100, (long)name, 0xc2, 0600, 0, 0);
    require(fd >= 0 && call(46, fd, 2 * page, 0, 0, 0, 0) == 0, "size backing file");
    get_info(&current);
    require(current.totalram == before.totalram && current.freeram + 2 * page == before.freeram,
            "sysinfo accounts for two RAMFS payload frames");
    long shared = call(222, 0, 3 * page, 3, 1, fd, 0);
    long identical = call(222, 0, page, 1, 1, fd, page);
    long private = call(222, 0, 2 * page, 3, 2, fd, 0);
    require(shared > 0 && identical > 0 && private > 0, "construct mappings");
    volatile char *a = (void *)shared;
    volatile char *alias = (void *)identical;
    volatile char *b = (void *)private;

    a[0] = 'A';
    a[page] = 'B';
    b[0] = 'C';
    expect_fd_byte(fd, 0, 'A');
    require(*alias == 'B' && b[page] == 0, "canonical alias before sync");
    require(sync_range(shared, page + 1, 4) == 0, "rounded shared MS_SYNC");
    require(sync_range(private, page, 4 | 2) == 0, "private MS_SYNC and MS_INVALIDATE");
    expect_fd_byte(fd, 0, 'A');
    expect_fd_byte(fd, page, 'B');
    require(b[0] == 'C' && *alias == 'B', "no private writeback or stale alias");
    require(sync_range(shared, 3 * page, 1) == 0, "async over reserved EOF page");
    require(call(226, shared + page, page, 0, 0, 0, 0) == 0, "protect shared page");
    require(sync_range(shared, 3 * page, 4 | 2) == 0, "PROT_NONE and EOF are mapped");
    require(call(226, shared + page, page, 3, 0, 0, 0) == 0 && a[page] == 'B',
            "restore protection");
    require(sync_range(shared + 1, 0, 4) == -22, "unaligned zero length");
    require(sync_range(shared, 0, 5) == -22, "conflicting flags");
    require(sync_range(shared, page, 8) == -22, "unknown flags");
    require(sync_range(shared, -1, 4) == -12, "rounding overflow");
    require(sync_range(0, 0, 0) == 0 && sync_range(0, page, 4) == -12, "zero and unmapped");

    int status = -1;
    long child = call(220, 17, 0, 0, 0, 0, 0);
    require(child >= 0, "fork");
    if (child == 0) {
        get_info(&current);
        require(current.procs == 2, "sysinfo counts the new child");
        a[page] = 'F';
        require(sync_range(shared + page, page, 4) == 0, "child shared sync");
        b[0] = 'P';
        require(sync_range(private, page, 4) == 0, "child private sync");
        end(0);
    }
    require(call(260, child, (long)&status, 0, 0, 0, 0) == child && status == 0, "reap");
    get_info(&current);
    require(current.procs == before.procs && current.uptime >= before.uptime,
            "sysinfo count after reap and monotonic uptime");
    require(*alias == 'F' && a[page] == 'F' && b[0] == 'C', "fork visibility");
    expect_fd_byte(fd, page, 'F');
    require(call(57, fd, 0, 0, 0, 0, 0) == 0, "close fd");
    require(call(35, -100, (long)name, 0, 0, 0, 0) == 0, "unlink");
    require(sync_range(shared, 2 * page, 0) == 0 && *alias == 'F', "mapping pins old inode");
    require(call(215, shared + page, page, 0, 0, 0, 0) == 0, "make hole");
    require(sync_range(shared, 3 * page, 4) == -12 && a[0] == 'A',
            "hole reported and adjacent range preserved");
    require(call(215, shared, 3 * page, 0, 0, 0, 0) == 0, "clear shared range");
    require(call(215, identical, page, 0, 0, 0, 0) == 0, "clear alias");
    require(call(215, private, 2 * page, 0, 0, 0, 0) == 0, "clear private");
    out("SYSINFO ABI AND FRAME ACCOUNTING OK\n");
    out("MSYNC RANGE AND SHARED DATA OK\n");
    end(0);
}
