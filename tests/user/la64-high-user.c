/* Original LA64 fixed-address ELF and raw clone ABI probe. */
static long call(long number, long x0, long x1, long x2, long x3, long x4, long x5)
{
    register long a0 asm("$a0") = x0;
    register long a1 asm("$a1") = x1;
    register long a2 asm("$a2") = x2;
    register long a3 asm("$a3") = x3;
    register long a4 asm("$a4") = x4;
    register long a5 asm("$a5") = x5;
    register long a7 asm("$a7") = number;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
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
        out("LA HIGH FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static volatile int parent_tid = -7;
static volatile int child_tid = -9;

__attribute__((noreturn)) void _start(void)
{
    const long flags = 0x00100000 | 0x01000000 | 17;
    long base = call(214, 0, 0, 0, 0, 0, 0);
    require((long)_start >= 0x120000000L && base > 0x120000000L, "fixed ELF and brk");
    volatile char *image_tail = (void *)(base - 1);
    require(*image_tail == 0, "zero-filled final image page");
    *image_tail = 'b';
    require(call(214, base + 8192, 0, 0, 0, 0, 0) == base + 8192, "grow high brk");
    require(call(278, base, 16, 0, 0, 0, 0) == 16, "getrandom high copyout");
    volatile char *heap = (void *)base;
    heap[0] = 'h';
    require(call(64, 1, 0x80200000L, 1, 0, 0, 0) == -14, "kernel gap copy");
    require(call(222, 0x80200000L, 4096, 3, 0x32, -1, 0) == -22, "kernel gap fixed mmap");
    require(call(222, 0x3ffff000L, 8192, 3, 0x32, -1, 0) == -22, "low window crossing");
    require(call(222, 0x13ffff000L, 8192, 3, 0x32, -1, 0) == -22, "high window crossing");
    long map = call(222, 0x130000000L, 4096, 3, 0x32, -1, 0);
    require(map == 0x130000000L, "high fixed mapping");
    volatile char *page = (void *)map;
    page[0] = 'm';
    require(call(226, map, 4096, 1, 0, 0, 0) == 0, "high protect");

    // On LA the fourth argument is ctid and the fifth is unused TLS here.
    require(call(220, flags, 0, (long)&parent_tid, 1, (long)&child_tid, 0) == -14,
            "invalid ctid cannot use the TLS slot");
    require(parent_tid == -7 && child_tid == -9, "failed clone preserved TIDs");
    long pid = call(220, flags, 0, (long)&parent_tid, (long)&child_tid, 1, 0);
    require(pid >= 0, "LA clone TID order");
    if (pid == 0) {
        require(child_tid == call(172, 0, 0, 0, 0, 0, 0), "child TID copied out");
        require(parent_tid == -7 && heap[0] == 'h' && page[0] == 'm', "high fork inheritance");
        require(*image_tail == 'b', "startup tail inherited");
        *image_tail = 't';
        heap[0] = 'c';
        end(0);
    }
    int status = -1;
    require(call(260, pid, (long)&status, 0, 0, 0, 0) == pid && status == 0, "wait child");
    require(parent_tid == pid && child_tid == -9 && heap[0] == 'h', "high fork isolation");
    require(*image_tail == 'b', "startup tail fork isolation");
    require(call(215, map, 4096, 0, 0, 0, 0) == 0, "high unmap");
    require(call(64, 1, map, 1, 0, 0, 0) == -14, "unmapped high copy");
    out("LA HIGH ELF AND CLONE TID OK\n");
    end(0);
}
