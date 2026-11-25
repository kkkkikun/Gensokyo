/* Original RV64 readv user probe: regular files, cursor sharing, pipes, blocking and faults. */
typedef unsigned long word;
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
    while (s[n]) ++n;
    call(64, 1, (long)s, n, 0);
}
__attribute__((noreturn)) static void end(long n) {
    call(93, n, 0, 0, 0);
    for (;;) {}
}
static void require(int ok, const char *s) {
    if (!ok) {
        out("READV FAIL ");
        out(s);
        out("\n");
        end(99);
    }
}
static int eq(const char *a, const char *b, int n) {
    for (int i = 0; i < n; ++i) {
        if (a[i] != b[i]) return 0;
    }
    return 1;
}
struct vec {
    void *base;
    word len;
};
static long open(const char *s, long flags) {
    return call(56, -100, (long)s, flags, 0600);
}
static long pos(long fd) { return call(62, fd, 0, 1, 0); }
static long seek0(long fd) { return call(62, fd, 0, 0, 0); }
static long readv(long fd, const struct vec *v, long cnt) {
    return call(65, fd, (long)v, cnt, 0);
}

#ifndef DEADLOCK
static char large[6000], readback1[2500], readback2[3500], readback3[2000];
static struct vec empty_vecs[1024];
#endif

__attribute__((noreturn)) void _start(void) {
#ifdef DEADLOCK
    int p[2];
    char b[8];
    struct vec v = {b, sizeof(b)};
    require(call(59, (long)p, 0, 0, 0) == 0, "deadlock pipe pair");
    out("READV deliberate all-blocked pipe readv begins\n");
    readv(p[0], &v, 1);
    require(0, "deadlock readv unexpectedly resumed");
#else
    char b1[32] = {0}, b2[32] = {0}, b3[32] = {0}, b4[32] = {0};
    long fd = open("/tmp/readv-data", 0xc2);
    require(fd == 3, "create file");
    require(call(64, fd, (long)"abcdefghij", 10, 0) == 10 && seek0(fd) == 0, "seed file");
    long dupfd = call(23, fd, 0, 0, 0);
    require(dupfd == 4, "dup file");

    struct vec v3[3] = {{b1, 2}, {(void *)1, 0}, {b2, 3}};
    require(readv(fd, v3, 3) == 5 && eq(b1, "ab", 2) && eq(b2, "cde", 3), "scatter with zero len");
    require(pos(fd) == 5 && pos(dupfd) == 5, "dup shares cursor advance");

    struct vec v2[2] = {{b3, 2}, {b4, 10}};
    require(readv(dupfd, v2, 2) == 5 && eq(b3, "fg", 2) && eq(b4, "hij", 3), "eof short scatter");
    require(pos(fd) == 10 && pos(dupfd) == 10, "cursor at eof");
    struct vec eof_bad = {(void *)1, 4};
    require(readv(fd, &eof_bad, 1) == 0, "eof ignores bad pointer");

    long memory = call(222, 0, 8192, 3, 0x22);
    require(memory > 0 && call(226, memory + 4096, 4096, 0, 0) == 0, "guard page");
    unsigned char *tail = (unsigned char *)(memory + 4096 - 2);
    tail[0] = 0x55;
    tail[1] = 0x66;

    require(seek0(fd) == 0, "rewind before fault tests");
    struct vec cross[1] = {{tail, 4}};
    require(readv(fd, cross, 1) == -14 && tail[0] == 0x55 && tail[1] == 0x66, "cross-page first fault untouched");
    require(pos(fd) == 0, "first fault leaves cursor 0");

    for (int i = 0; i < 32; ++i) b1[i] = 0;
    struct vec prefix[2] = {{b1, 3}, {tail, 4}};
    require(readv(fd, prefix, 2) == 3 && eq(b1, "abc", 3), "second-vector fault returns prefix");
    require(tail[0] == 0x55 && tail[1] == 0x66 && pos(fd) == 3 && pos(dupfd) == 3, "prefix advances shared cursor cleanly");

    require(seek0(fd) == 0, "rewind for alias");
    for (int i = 0; i < 32; ++i) b2[i] = 0;
    struct vec alias[2] = {{&alias[1], 8}, {b2, 2}};
    require(readv(fd, alias, 2) == 10 && eq((const char *)&alias[1], "abcdefgh", 8) && eq(b2, "ij", 2), "snapshot protects alias table");
    require(pos(fd) == 10, "alias cursor 10");

    require(seek0(fd) == 0, "rewind for heap >8 iov");
    char b10[10] = {0};
    struct vec v10[10];
    for (int i = 0; i < 10; ++i) {
        v10[i].base = &b10[i];
        v10[i].len = 1;
    }
    require(readv(fd, v10, 10) == 10 && eq(b10, "abcdefghij", 10) && pos(fd) == 10, "heap iovec >8 path");

    long wo = open("/tmp/readv-data", 1);
    long dir = open("/tmp", 0x10000);
    struct vec one = {b1, 2};
    require(wo >= 0 && dir >= 0, "open wo/dir");
    require(readv(-1, &one, 1) == -9, "bad fd");
    require(readv(wo, &one, 1) == -9 && readv(1, &one, 1) == -9 && readv(0, &one, 1) == -95, "mode and console errors");
    require(readv(dir, &one, 1) == -21 && readv(dir, &one, 0) == -21, "EISDIR check");
    require(readv(fd, (const struct vec *)1, 0) == 0, "iovcnt 0 ignores table");
    require(readv(fd, &one, -1) == -22 && readv(fd, &one, 1025) == -22, "iovcnt bounds");
    require(readv(fd, (const struct vec *)1, 1) == -14, "bad iov table");
    struct vec ov[2] = {{b1, 0x7fffffffffffffffUL}, {b2, 1}};
    struct vec neg_len = {b1, (word)-1L};
    require(readv(fd, ov, 2) == -22 && readv(fd, &neg_len, 1) == -22, "length/sum overflow");
    require(readv(fd, empty_vecs, 1024) == 0, "1024 empty vectors");
    call(57, wo, 0, 0, 0);
    call(57, dir, 0, 0, 0);

    for (int i = 0; i < 6000; ++i) large[i] = (char)('A' + (i % 26));
    long largefd = open("/tmp/readv-large", 0xc2);
    require(largefd >= 0 && call(64, largefd, (long)large, 4096, 0) == 4096 && call(64, largefd, (long)(large + 4096), 1904, 0) == 1904, "write 6000");
    require(seek0(largefd) == 0, "rewind large");
    struct vec lv[2] = {{readback1, 2500}, {readback2, 3500}};
    require(readv(largefd, lv, 2) == 4096 && pos(largefd) == 4096, "bounded 4096 short readv");
    require(eq(readback1, large, 2500) && eq(readback2, large + 2500, 1596), "4096 prefix exact");
    struct vec lv2 = {readback3, 2000};
    require(readv(largefd, &lv2, 1) == 1904 && eq(readback3, large + 4096, 1904) && pos(largefd) == 6000, "remainder readv");
    call(57, largefd, 0, 0, 0);

    long disk = open("/sample.bin", 0);
    require(disk >= 0, "open /sample.bin");
    struct vec dv[2] = {{b1, 2}, {b2, 2}};
    require(readv(disk, dv, 2) == 4 && eq(b1, "ab", 2) && eq(b2, "cd", 2) && pos(disk) == 4, "disk readv part 1");
    struct vec dv2 = {b3, 10};
    require(readv(disk, &dv2, 1) == 2 && eq(b3, "ef", 2) && readv(disk, &eof_bad, 1) == 0, "disk readv eof");
    call(57, disk, 0, 0, 0);

    require(seek0(fd) == 0, "rewind for fork");
    long child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork file test");
    if (child == 0) {
        struct vec cv[2] = {{b1, 2}, {b2, 2}};
        require(readv(dupfd, cv, 2) == 4 && eq(b1, "ab", 2) && eq(b2, "cd", 2), "child file readv");
        end(0);
    }
    int status = 0;
    require(call(260, child, (long)&status, 0, 0) == child && status == 0, "reap file child");
    require(pos(fd) == 4 && pos(dupfd) == 4, "fork shares cursor");
    struct vec rem = {b3, 10};
    require(readv(fd, &rem, 1) == 6 && eq(b3, "efghij", 6), "parent reads post-fork tail");
    call(57, dupfd, 0, 0, 0);
    call(57, fd, 0, 0, 0);
    out("READV file/cursor/errors/alias/disk OK\n");

    int p[2];
    require(call(59, (long)p, 0x800, 0, 0) == 0, "nonblock pipe");
    require(readv(p[1], &one, 1) == -9, "pipe writer readv EBADF");
    require(readv(p[0], &one, 1025) == -22 && readv(p[0], &one, -1) == -22, "pipe invalid iovcnt before block");
    require(readv(p[0], (const struct vec *)1, 1) == -14, "pipe bad iov table before block");
    struct vec zero_vec = {(void *)1, 0};
    require(readv(p[0], (const struct vec *)1, 0) == 0 && readv(p[0], &zero_vec, 1) == 0, "pipe zero total no EAGAIN");
    require(readv(p[0], &one, 1) == -11, "pipe empty EAGAIN");

    require(call(64, p[1], (long)"0123456789", 10, 0) == 10, "seed pipe 10B");
    struct vec p_first_fault[2] = {{(void *)1, 4}, {b1, 2}};
    require(readv(p[0], p_first_fault, 2) == -14, "pipe first fault -14");
    struct vec p_pref[2] = {{b1, 3}, {tail, 4}};
    for (int i = 0; i < 32; ++i) b1[i] = 0;
    require(readv(p[0], p_pref, 2) == 3 && eq(b1, "012", 3) && tail[0] == 0x55 && tail[1] == 0x66, "pipe later fault keeps prefix");
    struct vec p_alias[2] = {{&p_alias[1], 5}, {b2, 2}};
    for (int i = 0; i < 32; ++i) b2[i] = 0;
    require(readv(p[0], p_alias, 2) == 7 && eq((const char *)&p_alias[1], "34567", 5) && eq(b2, "89", 2), "pipe alias preserves remaining bytes");
    require(readv(p[0], &one, 1) == -11, "pipe drained");

    require(call(64, p[1], (long)"ABCDEFGHIJKL", 12, 0) == 12, "seed pipe 12B");
    char b12[12] = {0};
    struct vec v12[12];
    for (int i = 0; i < 12; ++i) {
        v12[i].base = &b12[i];
        v12[i].len = 1;
    }
    require(readv(p[0], v12, 12) == 12 && eq(b12, "ABCDEFGHIJKL", 12), "pipe heap >8 iov");

    require(call(64, p[1], (long)"XY", 2, 0) == 2 && call(57, p[1], 0, 0, 0) == 0, "write XY then close writer");
    struct vec p_eof[2] = {{b1, 1}, {b2, 4}};
    require(readv(p[0], p_eof, 2) == 2 && b1[0] == 'X' && b2[0] == 'Y', "pipe drains buffered bytes after writer close");
    require(readv(p[0], &eof_bad, 1) == 0, "pipe closed empty EOF");
    call(57, p[0], 0, 0, 0);

    require(call(59, (long)p, 0, 0, 0) == 0, "blocking pipe 1");
    child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork blocking reader 1");
    if (child == 0) {
        call(57, p[1], 0, 0, 0);
        for (int i = 0; i < 32; ++i) { b1[i] = 0; b2[i] = 0; }
        struct vec bv[2] = {{b1, 2}, {b2, 10}};
        require(readv(p[0], bv, 2) == 5 && eq(b1, "he", 2) && eq(b2, "llo", 3), "blocked reader wakes with short data");
        require(readv(p[0], bv, 2) == 0, "blocked reader wakes with EOF");
        call(57, p[0], 0, 0, 0);
        end(7);
    }
    call(57, p[0], 0, 0, 0);
    require(call(64, p[1], (long)"hello", 5, 0) == 5, "wake blocked pipe reader");
    call(57, p[1], 0, 0, 0);
    require(call(260, child, (long)&status, 0, 0) == child && status == (7 << 8), "reap blocked reader 1");

    require(call(59, (long)p, 0, 0, 0) == 0, "blocking pipe 2");
    child = call(220, 17, 0, 0, 0);
    require(child >= 0, "fork blocking reader 2");
    if (child == 0) {
        call(57, p[1], 0, 0, 0);
        for (int i = 0; i < 12; ++i) b12[i] = 0;
        require(readv(p[0], v12, 12) == 12 && eq(b12, "0123456789ab", 12), "blocked >8 vector reader wakes");
        call(57, p[0], 0, 0, 0);
        end(8);
    }
    call(57, p[0], 0, 0, 0);
    require(call(64, p[1], (long)"0123456789ab", 12, 0) == 12, "wake >8 vector reader");
    call(57, p[1], 0, 0, 0);
    require(call(260, child, (long)&status, 0, 0) == child && status == (8 << 8), "reap blocked reader 2");

    require(call(215, memory, 8192, 0, 0) == 0, "unmap guard");
    out("READV pipe/block/eof/prefix OK\nREADV PROBE COMPLETE\n");
    end(0);
#endif
}
