/* Original LA64 probe for real read-only partition mounts. */
static long call(long nr, long p0, long p1, long p2, long p3, long p4)
{
    register long a0 asm("$a0") = p0;
    register long a1 asm("$a1") = p1;
    register long a2 asm("$a2") = p2;
    register long a3 asm("$a3") = p3;
    register long a4 asm("$a4") = p4;
    register long a7 asm("$a7") = nr;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a4), "r"(a7) : "memory");
    return a0;
}

static void out(const char *text)
{
    long length = 0;
    while (text[length]) {
        ++length;
    }
    call(64, 1, (long)text, length, 0, 0);
}

static __attribute__((noreturn)) void end(long status)
{
    call(93, status, 0, 0, 0, 0);
    for (;;) {}
}

static void require(int result, const char *context)
{
    if (!result) {
        out("VFAT FAIL ");
        out(context);
        out("\n");
        end(99);
    }
}

static long mount(const char *source, const char *target, const char *type)
{
    return call(40, (long)source, (long)target, (long)type, 0, 0);
}

static long umount(const char *target)
{
    return call(39, (long)target, 0, 0, 0, 0);
}

static long open(const char *path, long flags)
{
    return call(56, -100, (long)path, flags, 0600, 0);
}

static void close(long fd)
{
    require(call(57, fd, 0, 0, 0, 0) == 0, "close");
}

static void expect_contents(const char *path, const char *expected, long len)
{
    char bytes[16];
    long fd = open(path, 0);
    require(fd >= 0, "open expected file");
    require(call(63, fd, (long)bytes, sizeof(bytes), 0, 0) == len, "read expected size");
    for (long i = 0; i < len; ++i) {
        require(bytes[i] == expected[i], "expected file contents");
    }
    close(fd);
}

__attribute__((noreturn)) void _start(void)
{
    const char *partition = "/dev/vda2";
    expect_contents("/mnt/lower.txt", "lower\n", 6);
    require(mount("/dev/vda4", "/mnt", "vfat") == -2, "missing partition");
    require(mount("/dev/vda3", "/mnt", "vfat") == -22, "malformed FAT32");
    require(mount("/dev/vda1", "/mnt", "vfat") == -22, "non-FAT partition");
    require(mount(partition, "/mnt/lower.txt", "vfat") == -20, "non-directory mountpoint");
    require(mount(partition, "/mnt", "ext4") == -19, "unknown mount type");
    require(mount(partition, "/proc", "vfat") == -16, "protected proc mount");
    require(umount("/mnt") == -22, "unmounted target");
    expect_contents("/mnt/lower.txt", "lower\n", 6);
    require(mount(partition, "/mnt", "vfat") == 0, "mount partition");
    require(mount(partition, "/mnt2", "vfat") == -16, "one mount slot");
    require(open("/mnt/lower.txt", 0) == -2, "lower covered");
    expect_contents("/mnt2/lower.txt", "lower\n", 6);
    expect_contents("/mnt/subdir/inner.txt", "nested\n", 7);
    expect_contents("/mnt/subdir/../../mnt2/lower.txt", "lower\n", 6);
    expect_contents("/mnt/longfi~1.txt", "alias\n", 6);
    require(open("/mnt/hello.txt", 1) == -30, "read-only file");
    require(open("/mnt/subdir/new.txt", 0x41) == -30, "read-only directory");
    require(call(35, -100, (long)"/mnt", 0x200, 0, 0) == -16, "mountpoint removal");

    char bytes[1200];
    long corrupt = open("/mnt/bad.txt", 0);
    require(corrupt >= 0, "open cyclic fixture");
    require(call(63, corrupt, (long)bytes, sizeof(bytes), 0, 0) == -5, "cyclic chain refused");
    close(corrupt);
    long fd = open("/mnt/hello.txt", 0);
    require(fd >= 0, "open multi-cluster file");
    require(call(63, fd, (long)bytes, sizeof(bytes), 0, 0) == 1123, "full multi-cluster read");
    for (long i = 0; i < 1123; ++i) {
        require(bytes[i] == 'A' + i % 23, "fragmented cluster bytes");
    }
    require(call(62, fd, 500, 0, 0, 0) == 500, "seek");
    require(call(63, fd, (long)bytes, 30, 0, 0) == 30, "cross-cluster subrange");
    for (long i = 0; i < 30; ++i) {
        require(bytes[i] == 'A' + (i + 500) % 23, "subrange bytes");
    }
    long duplicate = call(23, fd, 0, 0, 0, 0);
    require(duplicate >= 0, "dup");
    close(fd);
    require(umount("/mnt") == -16, "open description pins mount");
    close(duplicate);
    long directory = open("/mnt", 0x10000);
    require(directory >= 0 && call(61, directory, (long)bytes, sizeof(bytes), 0, 0) > 0, "getdents");
    require(umount("/mnt") == -16, "directory description pins mount");
    close(directory);
    require(call(49, (long)"/mnt/subdir", 0, 0, 0, 0) == 0, "chdir into mount");
    expect_contents("./inner.txt", "nested\n", 7);
    require(umount("/mnt") == -16, "cwd pins mount");
    require(call(49, (long)"/", 0, 0, 0, 0) == 0, "leave mount");
    require(umount("/mnt/subdir") == -22, "subdirectory cannot unmount");
    require(umount("/mnt") == 0, "unmount");
    expect_contents("/mnt/lower.txt", "lower\n", 6);
    require(open("/mnt/hello.txt", 0) == -2, "mounted contents detached");
    require(mount(partition, "/mnt", "vfat") == 0 && umount("/mnt") == 0, "remount");
    out("VFAT PARTITION READ AND UNMOUNT OK\n");
    end(0);
}
