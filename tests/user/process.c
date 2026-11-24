/* Original directed process probe, not an upstream score. No hosted libc. */
typedef unsigned long word;
static volatile word cookie = 42;

static long call(long number, long x0, long x1, long x2, long x3) {
    register long a0 __asm__("a0") = x0;
    register long a1 __asm__("a1") = x1;
    register long a2 __asm__("a2") = x2;
    register long a3 __asm__("a3") = x3;
    register long a4 __asm__("a4") = 0;
    register long a5 __asm__("a5") = 0;
    register long a7 __asm__("a7") = number;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7) : "memory");
    return a0;
}

static void out(const char *text) {
    long length = 0;
    while (text[length]) ++length;
    call(64, 1, (long)text, length, 0);
}

__attribute__((noreturn)) static void end(long code) {
    call(93, code, 0, 0, 0);
    for (;;) {}
}

static void require(int condition, const char *message) {
    if (!condition) { out(message); end(99); }
}

__attribute__((noreturn)) void _start(void) {
    long parent = call(172, 0, 0, 0, 0);
    long supervisor = call(173, 0, 0, 0, 0);
    require(supervisor > 0 && supervisor != parent,"PROCESS FAIL: supervisor identity\n");
    long start = call(214, 0, 0, 0, 0);
    require(start > 0 && call(214, start + 4096, 0, 0, 0) == start + 4096, "PROCESS FAIL: heap setup\n");
    volatile unsigned char *heap = (void *)start;
    heap[0] = 31;
    long child = call(220, 17, 0, 0, 0);
    require(child >= 0, "PROCESS FAIL: fork\n");
    if (child == 0) {
        require(call(172, 0, 0, 0, 0) != parent && call(173, 0, 0, 0, 0) == parent, "PROCESS FAIL: child identity\n");
        require(cookie == 42 && heap[0] == 31, "PROCESS FAIL: child memory contents\n");
        cookie = 90;
        heap[0] = 77;
        require(call(214, start, 0, 0, 0) == start, "PROCESS FAIL: child shrink\n");
        call(124, 0, 0, 0, 0);
        end(7);
    }
    int status = 0x12345678;
    /* Child yielded once: this ready-child case must not touch address 1. */
    require(call(260, child, 1, 1, 0) == 0, "PROCESS FAIL: WNOHANG\n");
    require(call(260, child, (long)&status, 0, 0) == child && status == (7 << 8), "PROCESS FAIL: wait status/retry\n");
    require(cookie == 42 && heap[0] == 31 && call(214, 0, 0, 0, 0) == start + 4096, "PROCESS FAIL: parent memory changed\n");
    require(call(260, -1, (long)&status, 0, 0) == -10, "PROCESS FAIL: ECHILD\n");
    require(call(260, -2147483647L - 1, 0, 0, 0) == -3, "PROCESS FAIL: pid width/INT_MIN\n");
    require(call(220, 256, 0, 0, 0) == -22, "PROCESS FAIL: clone flags\n");
    child = call(220, 17, 0, 0, 0);
    if (child == 0) end(8);
    require(child > 0 && call(260, child, 1, 0, 0) == -14, "PROCESS FAIL: bad wait pointer\n");
    require(call(260, child, (long)&status, 0, 0) == -10, "PROCESS FAIL: EFAULT child was not consumed\n");
    out("PROCESS isolation, lineage, heap and wait error semantics OK\n");

    child = call(220, 17, 0, 0, 0);
    if (child == 0) {
        /* Outside this image/1MiB heap and the top-of-window stack page. */
        *(volatile word *)0x20000000UL = 1;
        end(99);
    }
    status = -1;
    require(child > 0 && call(260, child, (long)&status, 0, 0) == child && status == 11, "PROCESS FAIL: child fault status\n");
    require(cookie == 42 && heap[0] == 31, "PROCESS FAIL: child fault damaged parent\n");
    out("PROCESS child fault isolated and reaped OK\n");

    long ids[64];
    int count = 0;
    for (; count < 64; ++count) {
        long pid = call(220, 17, 0, 0, 0);
        if (pid == 0) end(5);
        if (pid == -11) break;
        require(pid > 0, "PROCESS FAIL: slot allocation\n");
        ids[count] = pid;
    }
    require(count == 63, "PROCESS FAIL: zombie PID capacity\n");
    for (int i = 0; i < count; ++i) {
        status = -1;
        require(call(260, ids[i], (long)&status, 0, 0) == ids[i] && status == (5 << 8), "PROCESS FAIL: zombie reap\n");
    }
    child = call(220, 17, 0, 0, 0);
    if (child == 0) end(9);
    require(child > 0 && call(260, child, (long)&status, 0, 0) == child && status == (9 << 8), "PROCESS FAIL: capacity reuse\n");
    out("PROCESS zombie capacity and reuse OK\n");

    child = call(220, 17, 0, 0, 0);
    if (child == 0) {
        long grandchild = call(220, 17, 0, 0, 0);
        require(grandchild >= 0, "PROCESS FAIL: grandchild\n");
        if (grandchild == 0) {
            call(124, 0, 0, 0, 0);
            require(call(173, 0, 0, 0, 0) == supervisor, "PROCESS FAIL: orphan parent\n");
            out("PROCESS orphan adopted by kernel supervisor OK\n");
            end(0);
        }
        end(0);
    }
    require(child > 0 && call(260, child, (long)&status, 0, 0) == child && status == 0, "PROCESS FAIL: orphan ancestor wait\n");
    out("PROCESS PROBE COMPLETE\n");
    end(0);
}
