/* Original raw-ABI file lifecycle probe, not an upstream LTP/basic score. */
typedef unsigned long word;
static long call5(long number, long x0, long x1, long x2, long x3, long x4) {
#if defined(__loongarch__)
    register long a0 __asm__("$a0") = x0, a1 __asm__("$a1") = x1;
    register long a2 __asm__("$a2") = x2, a3 __asm__("$a3") = x3;
    register long a4 __asm__("$a4") = x4, a5 __asm__("$a5") = 0;
    register long a7 __asm__("$a7") = number;
    __asm__ volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                     "r"(a4), "r"(a5), "r"(a7) : "memory");
#else
    register long a0 __asm__("a0") = x0, a1 __asm__("a1") = x1;
    register long a2 __asm__("a2") = x2, a3 __asm__("a3") = x3;
    register long a4 __asm__("a4") = x4, a5 __asm__("a5") = 0;
    register long a7 __asm__("a7") = number;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                     "r"(a4), "r"(a5), "r"(a7) : "memory");
#endif
    return a0;
}
static long call(long number, long x0, long x1, long x2, long x3) {
    return call5(number, x0, x1, x2, x3, 0);
}
static void out(const char *p) { long n=0; while(p[n]) ++n; call(64,1,(long)p,n,0); }
__attribute__((noreturn)) static void end(long status) { call(93,status,0,0,0); for(;;){} }
static void require(int ok, const char *message) { if(!ok){out(message);end(99);} }
static int equal(const char *a,const char *b) { while(*a && *a==*b){++a;++b;} return *a==*b; }
static long openat(long fd,const char *p,long flags) {return call(56,fd,(long)p,flags,0);}
static int read_one(long fd,char expected) {char byte=0;return call(63,fd,(long)&byte,1,0)==1 && byte==expected;}

/* The same user pointer can name a different path on every syscall.
 * Closing an fd must also invalidate all previously observed ready bits. */
static void check_slice_cache(void)
{
    char path[] = "/tmp/slice-a";
    word stat[16];
    long fd = call(56, -100, (long)path, 0xc2, 0600);
    require(fd >= 0 && call(79, -100, (long)path, (long)stat, 0) == 0 && stat[6] == 0,
            "FD FAIL cache setup\n");
    require(call(64, fd, (long)"abc", 3, 0) == 3
            && call(79, -100, (long)path, (long)stat, 0) == 0 && stat[6] == 3,
            "FD FAIL cache stale metadata\n");
    path[sizeof(path) - 2] = 'b';
    require(call(79, -100, (long)path, (long)stat, 0) == -2, "FD FAIL stale path key\n");
    path[sizeof(path) - 2] = 'a';
    require(call(24, fd, 70, 0, 0) == 70, "FD FAIL cache dup\n");
    word zero[2] = {0}, r[2] = {0, 64}, w[2] = {0, 64}, x[2] = {0, 64};
    for (int n = 0; n < 3; ++n) {
        x[1] = 64;
        require(call5(72, 71, (long)r, (long)w, (long)x, (long)zero) == 2
                && r[1] == 64 && w[1] == 64 && x[1] == 0, "FD FAIL cached ready sets\n");
    }
    require(call(57, 70, 0, 0, 0) == 0
            && call5(72, 71, (long)r, 0, 0, (long)zero) == -9 && r[1] == 64,
            "FD FAIL stale ready fd\n");
    require(call(79, -100, (long)path, (long)stat, 0) == 0
            && call(35, -100, (long)path, 0, 0) == 0
            && openat(-100, path, 0) == -2
            && call(80, fd, (long)stat, 0, 0) == 0 && stat[6] == 3
            && call(57, fd, 0, 0, 0) == 0, "FD FAIL stale unlinked path\n");
}

static void check_path_truncate(void)
{
    enum { TRUNCATE = 45 };
    const char *directory = "/tmp/truncate-probe";
    const char *absolute = "/tmp/truncate-probe/state";
    require(call(34, -100, (long)directory, 0700, 0) == 0
            && call(49, (long)directory, 0, 0, 0) == 0, "FD FAIL truncate directory setup\n");
    long file = call(56, -100, (long)"state", 0xc2, 0600);
    require(file >= 0 && call(64, file, (long)"abcdefgh", 8, 0) == 8
            && call(62, file, 5, 0, 0) == 5, "FD FAIL truncate file setup\n");
    long twin = call(23, file, 0, 0, 0);
    require(twin >= 0, "FD FAIL truncate duplicate\n");

    unsigned long stat[16];
    require(call(TRUNCATE, (long)"./state", 3, 0, 0) == 0
            && call(80, twin, (long)stat, 0, 0) == 0 && stat[6] == 3
            && call(62, file, 0, 1, 0) == 5 && call(62, twin, 0, 1, 0) == 5,
            "FD FAIL relative truncate size and cursor\n");
    char bytes[8] = {0};
    require(call(67, twin, (long)bytes, sizeof(bytes), 0) == 3
            && bytes[0] == 'a' && bytes[1] == 'b' && bytes[2] == 'c',
            "FD FAIL truncate kept prefix and reached EOF\n");
    require(call(TRUNCATE, (long)absolute, 6, 0, 0) == 0
            && call(80, file, (long)stat, 0, 0) == 0 && stat[6] == 6,
            "FD FAIL absolute truncate growth\n");
    require(call(TRUNCATE, (long)absolute, 0x7fffffffffffffffL, 0, 0) == -27
            && call(TRUNCATE, 1, 1, 0, 0) == -14
            && call(TRUNCATE, 1, -1, 0, 0) == -22
            && call(TRUNCATE, (long)"missing", 1, 0, 0) == -2
            && call(TRUNCATE, (long)"state/", 1, 0, 0) == -20
            && call(TRUNCATE, (long)directory, 1, 0, 0) == -21
            && call(TRUNCATE, (long)"/sample.bin", 1, 0, 0) == -30,
            "FD FAIL truncate errno boundaries\n");
    require(call(67, twin, (long)bytes, sizeof(bytes), 0) == 6
            && bytes[0] == 'a' && bytes[1] == 'b' && bytes[2] == 'c'
            && bytes[3] == 0 && bytes[4] == 0 && bytes[5] == 0
            && call(62, file, 0, 1, 0) == 5,
            "FD FAIL truncate zero fill or failure preservation\n");
    require(call(57, file, 0, 0, 0) == 0 && call(57, twin, 0, 0, 0) == 0
            && call(35, -100, (long)"state", 0, 0) == 0
            && call(49, (long)"/", 0, 0, 0) == 0
            && call(35, -100, (long)directory, 0x200, 0) == 0,
            "FD FAIL truncate cleanup\n");
    out("FD pathname truncate size, zero fill, shared cursor and errors OK\n");
}

static void check_fallocate(void)
{
    enum { FALLOCATE = 47, KEEP_SIZE = 1 };
    const char *path = "/tmp/fallocate-probe";
    long file = call(56, -100, (long)path, 0xc2, 0600);
    require(file >= 0 && call(64, file, (long)"abc", 3, 0) == 3,
            "FD FAIL fallocate setup\n");
    // The shared LP64 stat layout places st_size at byte offset 48.
    unsigned long stat[16];
    char bytes[8] = {0};
    require(call(FALLOCATE, file, KEEP_SIZE, 2, 6) == 0
            && call(80, file, (long)stat, 0, 0) == 0 && stat[6] == 3
            && call(62, file, 0, 1, 0) == 3
            && call(67, file, (long)bytes, sizeof(bytes), 3) == 0,
            "FD FAIL fallocate KEEP_SIZE EOF and cursor\n");
    require(call(68, file, (long)"z", 1, 6) == 1
            && call(FALLOCATE, file, 0, 0, 1) == 0
            && call(FALLOCATE, file, 0, 7, 1) == 0
            && call(80, file, (long)stat, 0, 0) == 0 && stat[6] == 8
            && call(62, file, 0, 1, 0) == 3,
            "FD FAIL fallocate mode 0 grows without moving cursor or shrinking\n");
    long ro = openat(-100, path, 0);
    int ends[2];
    require(ro >= 0 && call(59, (long)ends, 0, 0, 0) == 0,
            "FD FAIL fallocate invalid target setup\n");
    require(call(FALLOCATE, -1, 0, 0, 1) == -9
            && call(FALLOCATE, ro, 0, 0, 1) == -9
            && call(FALLOCATE, ends[1], 0, 0, 1) == -29
            && call(FALLOCATE, file, 0, -1, 1) == -22
            && call(FALLOCATE, file, 0, 0, 0) == -22
            && call(FALLOCATE, file, 2, 0, 1) == -95
            && call(FALLOCATE, file, 0, 0x7fffffffffffffffL, 1) == -27
            && call(FALLOCATE, file, KEEP_SIZE, 0x7ffffffffffffffeL, 1) == -27,
            "FD FAIL fallocate errors\n");
    require(call(67, file, (long)bytes, sizeof(bytes), 0) == 8
            && bytes[0] == 'a' && bytes[1] == 'b' && bytes[2] == 'c'
            && bytes[3] == 0 && bytes[4] == 0 && bytes[5] == 0
            && bytes[6] == 'z' && bytes[7] == 0
            && call(62, file, 0, 1, 0) == 3, "FD FAIL fallocate bytes and failure rollback\n");
    require(call(57, ends[0], 0, 0, 0) == 0 && call(57, ends[1], 0, 0, 0) == 0
            && call(57, ro, 0, 0, 0) == 0 && call(57, file, 0, 0, 0) == 0
            && call(35, -100, (long)path, 0, 0) == 0, "FD FAIL fallocate cleanup\n");
    out("FD fallocate KEEP_SIZE, growth, bytes and errno OK\n");
}

static void check_file_sync(void)
{
    enum { FSYNC = 82, FDATASYNC = 83 };
    const char *directory = "/tmp/sync-probe";
    const char *path = "/tmp/sync-probe/item";
    require(call(34, -100, (long)directory, 0700, 0) == 0,
            "FD FAIL sync directory\n");
    long writer = call(56, -100, (long)path, 0xc2, 0600);
    long reader = openat(-100, path, 0);
    long dir = openat(-100, directory, 0x10000);
    require(writer >= 0 && reader >= 0 && dir >= 0
            && call(64, writer, (long)"abc", 3, 0) == 3,
            "FD FAIL sync file setup\n");
    require(call(FDATASYNC, writer, 0, 0, 0) == 0
            && call(FSYNC, reader, 0, 0, 0) == 0
            && call(FSYNC, dir, 0, 0, 0) == 0
            && call(62, writer, 0, 1, 0) == 3
            && call(62, reader, 0, 1, 0) == 0, "FD FAIL sync and cursors\n");
    require(call(35, -100, (long)path, 0, 0) == 0
            && call(FSYNC, writer, 0, 0, 0) == 0
            && call(FDATASYNC, reader, 0, 0, 0) == 0
            && read_one(reader, 'a') && read_one(reader, 'b') && read_one(reader, 'c'),
            "FD FAIL sync unlinked inode and readback\n");
    require(call(57, writer, 0, 0, 0) == 0
            && call(FSYNC, writer, 0, 0, 0) == -9
            && call(FDATASYNC, -1, 0, 0, 0) == -9,
            "FD FAIL sync invalid descriptor\n");
    long disk = openat(-100, "/sample.bin", 0);
    long proc = openat(-100, "/proc/meminfo", 0);
    int ends[2];
    require(disk >= 0 && proc >= 0 && call(59, (long)ends, 0, 0, 0) == 0,
            "FD FAIL sync unsupported setup\n");
    require(call(FSYNC, disk, 0, 0, 0) == -22
            && call(FDATASYNC, proc, 0, 0, 0) == -22
            && call(FSYNC, ends[0], 0, 0, 0) == -22
            && call(FDATASYNC, ends[1], 0, 0, 0) == -22
            && call(FSYNC, 1, 0, 0, 0) == -22,
            "FD FAIL sync unsupported target errors\n");
    require(call(57, disk, 0, 0, 0) == 0 && call(57, proc, 0, 0, 0) == 0
            && call(57, ends[0], 0, 0, 0) == 0 && call(57, ends[1], 0, 0, 0) == 0
            && call(57, reader, 0, 0, 0) == 0 && call(57, dir, 0, 0, 0) == 0
            && call(35, -100, (long)directory, 0x200, 0) == 0,
            "FD FAIL sync cleanup\n");
    out("FD RAM inode sync, unlinked ownership and unsupported targets OK\n");
}

struct statfs_info {
    unsigned long type, bsize, blocks, bfree, bavail, files, ffree;
    unsigned int fsid[2];
    unsigned long namelen, frsize, flags, spare[4];
};

_Static_assert(sizeof(struct statfs_info) == 120, "LP64 statfs size");

static void check_statfs(void)
{
    enum { STATFS = 43, FSTATFS = 44, FALLOCATE = 47, KEEP_SIZE = 1 };
    struct {
        struct statfs_info info;
        volatile unsigned long guard;
    } disk;
    disk.guard = 0xa55a555aUL;
    long sample = openat(-100, "/sample.bin", 0);
    require(sample >= 0 && call(FSTATFS, sample, (long)&disk.info, 0, 0) == 0
            && disk.info.type == 0xef53 && disk.info.bsize == 4096
            && disk.info.frsize == disk.info.bsize && disk.info.namelen == 255
            && disk.info.blocks == 4096 && disk.info.bfree > 0
            && disk.info.bfree <= disk.info.blocks && disk.info.bavail == 0
            && disk.info.files > disk.info.ffree && disk.info.ffree > 0
            && disk.info.flags == 0x21 && disk.guard == 0xa55a555aUL,
            "FD FAIL statfs disk geometry and ABI\n");
    for (int i = 0; i < 4; ++i) {
        require(disk.info.spare[i] == 0, "FD FAIL statfs reserved words\n");
    }

    const char *directory = "/tmp/statfs-probe";
    const char *path = "/tmp/statfs-probe/file";
    struct statfs_info before, during, after;
    require(call(34, -100, (long)directory, 0700, 0) == 0
            && call(STATFS, (long)directory, (long)&before, 0, 0) == 0
            && before.type == 0x858458f6UL && before.bsize == 4096
            && before.frsize == before.bsize && before.flags == 0x20
            && before.namelen == 255 && before.bavail == before.bfree
            && before.bfree >= 2 && before.ffree > 0
            && before.bfree <= before.blocks && before.ffree <= before.files
            && before.fsid[0] != disk.info.fsid[0],
            "FD FAIL statfs RAM volume\n");
    long fd = call(56, -100, (long)path, 0xc2, 0600);
    require(fd >= 0 && call(62, fd, 5, 0, 0) == 5
            && call(FALLOCATE, fd, KEEP_SIZE, 0, 8192) == 0
            && call(FSTATFS, fd, (long)&during, 0, 0) == 0
            && during.bfree + 2 == before.bfree && during.bavail + 2 == before.bavail
            && during.ffree + 1 == before.ffree && during.fsid[0] == before.fsid[0]
            && call(62, fd, 0, 1, 0) == 5, "FD FAIL statfs charged quota\n");
    require(call(35, -100, (long)path, 0, 0) == 0
            && call(FSTATFS, fd, (long)&after, 0, 0) == 0
            && after.bfree == during.bfree && after.ffree == during.ffree,
            "FD FAIL statfs unlinked live charge\n");
    require(call(FSTATFS, -1, 1, 0, 0) == -9
            && call(FSTATFS, fd, 1, 0, 0) == -14
            && call(STATFS, 1, (long)&after, 0, 0) == -14
            && call(STATFS, (long)path, (long)&after, 0, 0) == -2
            && call(FSTATFS, 1, (long)&after, 0, 0) == -95,
            "FD FAIL statfs error ordering\n");
    require(call(57, fd, 0, 0, 0) == 0
            && call(STATFS, (long)directory, (long)&after, 0, 0) == 0
            && before.bfree == after.bfree && before.ffree == after.ffree
            && call(57, sample, 0, 0, 0) == 0
            && call(35, -100, (long)directory, 0x200, 0) == 0,
            "FD FAIL statfs quota return and cleanup\n");
    out("FD statfs live quota, read-only disk geometry and LP64 ABI OK\n");
}

__attribute__((noreturn)) void _start(void) {
    char cwd[64];
    require(call(49,(long)"/",0,0,0)==0,"FD FAIL initial chdir\n");
    require(call(17,(long)cwd,sizeof(cwd),0,0)==2 && equal(cwd,"/"),"FD FAIL cwd root\n");
    long fd=openat(-100,"sample.bin",0);
    require(fd==3 && read_one(fd,'a'),"FD FAIL open/read\n");
    long copy=call(23,fd,0,0,0);
    require(copy==4 && read_one(copy,'b'),"FD FAIL dup offset\n");
    long independent=openat(999,"/sample.bin",0);
    require(independent==5 && read_one(independent,'a'),"FD FAIL independent open/absolute dirfd\n");
    require(call(57,independent,0,0,0)==0,"FD FAIL close independent\n");
    long child=call(220,17,0,0,0);
    require(child>=0,"FD FAIL fork\n");
    if(child==0) {
        require(read_one(fd,'c') && call(57,fd,0,0,0)==0 && read_one(copy,'d'),"FD FAIL child shared offset/local close\n");
        require(call(49,(long)"/workdir",0,0,0)==0,"FD FAIL child chdir\n");
        require(call(17,(long)cwd,sizeof(cwd),0,0)==9 && equal(cwd,"/workdir"),"FD FAIL child cwd\n");
        end(7);
    }
    int status=0;
    require(call(260,child,(long)&status,0,0)==child && status==(7<<8),"FD FAIL child wait\n");
    require(read_one(fd,'e') && call(17,(long)cwd,sizeof(cwd),0,0)==2 && equal(cwd,"/"),"FD FAIL parent offset/cwd\n");
    require(call(57,copy,0,0,0)==0 && read_one(fd,'f'),"FD FAIL parent local close\n");
    out("FD fork/dup share offsets; independent opens and local cwd/close OK\n");

    require(call(62,fd,0,0,0)==0,"FD FAIL seek start\n");
    require(call(63,fd,0x80200000,1,0)==-14 && call(62,fd,0,1,0)==0,"FD FAIL copy error advanced offset\n");
    require(call(62,fd,-1,0,0)==-22 && call(62,fd,0,1,0)==0,"FD FAIL invalid seek changed offset\n");
    require(call(62,fd,0,2,0)==26 && call(63,fd,1,4,0)==0,"FD FAIL seek EOF\n");
    require(call(63,fd,1,0,0)==0,"FD FAIL zero read\n");
    require(openat(-100,"/sample.bin/../workdir",0)==-20,"FD FAIL lexical path bypass\n");
    require(openat(-100,"/sample.bin/.",0)==-20,"FD FAIL dot bypass\n");
    require(openat(999,"sample.bin",0)==-9,"FD FAIL relative bad dirfd\n");
    require(openat(fd,"child",0)==-20,"FD FAIL file dirfd\n");
    require(openat(-100,(const char *)1,0)==-14,"FD FAIL path pointer\n");
    require(openat(-100,"missing",0)==-2,"FD FAIL missing path\n");
    require(openat(-100,"/sample.bin",1)==-30,"FD FAIL readonly write open\n");
    long dir=openat(-100,"/workdir",0x10000);
    long relative=openat(dir,"../sample.bin",0);
    require(dir==4 && relative==5 && read_one(relative,'a'),"FD FAIL relative dirfd parent\n");
    require(call(57,relative,0,0,0)==0 && call(57,dir,0,0,0)==0,"FD FAIL dir cleanup\n");
    require(call(49,(long)"/workdir/..",0,0,0)==0 && call(17,(long)cwd,sizeof(cwd),0,0)==2 && equal(cwd,"/"),"FD FAIL canonical cwd\n");
    require(call(17,(long)cwd,1,0,0)==-34,"FD FAIL cwd bound\n");
    require(call(57,fd,0,0,0)==0 && call(57,fd,0,0,0)==-9,"FD FAIL double close\n");
    out("FD path types, seek, EOF and error rollback OK\n");

    require(call(24,1,100,0,0)==100,"FD FAIL dup3 high fd\n");
    require(call(64,100,(long)"FD high descriptor output OK\n",29,0)==29,"FD FAIL high fd write\n");
    require(call(24,1,1,0,0)==-22 && call(24,1,101,1,0)==-22,"FD FAIL dup3 flags/same fd\n");
    require(call(57,100,0,0,0)==0,"FD FAIL high fd close\n");
    long ids[256]; int count=0;
    while(count<256){long n=call(23,1,0,0,0);if(n==-24)break;require(n>=3,"FD FAIL exhaust dup\n");ids[count++]=n;}
    require(count==253,"FD FAIL descriptor capacity\n");
    for(int i=0;i<count;++i)require(call(57,ids[i],0,0,0)==0,"FD FAIL exhaust cleanup\n");
    require(call(23,1,0,0,0)==3 && call(57,3,0,0,0)==0,"FD FAIL descriptor reuse\n");
    out("FD capacity/reuse and invalid targets OK\n");
    int pipe_fds[2];
    require(call(59,(long)pipe_fds,0,0,0)==0,"FD FAIL pipe for replacement\n");
    long pipe_read=pipe_fds[0], target=pipe_fds[1];
    long source=openat(-100,"sample.bin",0);
    require(source>=0 && call(62,source,2,0,0)==2 && call(25,source,2,1,0)==0,
            "FD FAIL setup duplicate source\n");
    require(call(24,-1,target,0,0)==-9 && call(24,source,target,1,0)==-22,
            "FD FAIL replacement errors\n");
    require(call(64,target,(long)"x",1,0)==1 && read_one(pipe_read,'x'),
            "FD FAIL rejected replacements closed original writer\n");
    require(call(24,source,target,0,0)==target && call(25,target,1,0,0)==0
            && call(25,source,1,0,0)==1,"FD FAIL replacement CLOEXEC independence\n");
    char byte=0;
    require(call(63,pipe_read,(long)&byte,1,0)==0,"FD FAIL replacing last writer did not produce EOF\n");
    require(read_one(target,'c') && read_one(source,'d'),"FD FAIL replacement offset not shared\n");
    require(call(24,source,target,0x80000,0)==target && call(25,target,1,0,0)==1
            && read_one(target,'e'),"FD FAIL O_CLOEXEC replacement of same open description\n");
    require(call(57,target,0,0,0)==0 && call(57,source,0,0,0)==0
            && call(57,pipe_read,0,0,0)==0,"FD FAIL replacement cleanup\n");
    out("FD dup3 atomic replacement, pipe EOF and local CLOEXEC OK\n");
    check_slice_cache();
    check_path_truncate();
    check_fallocate();
    check_file_sync();
    check_statfs();
    out("FD PROBE COMPLETE\n");
    end(0);
}
