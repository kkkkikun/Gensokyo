/* Original dual-architecture positioned vector I/O ABI probe. */
static long call_flags(long n, long x0, long x1, long x2, long x3, long flags)
{
#ifdef __loongarch__
    register long a0 asm("$a0") = x0, a1 asm("$a1") = x1;
    register long a2 asm("$a2") = x2, a3 asm("$a3") = x3;
    register long a4 asm("$a4") = 0x12345678, a5 asm("$a5") = flags;
    register long a7 asm("$a7") = n;
    asm volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#else
    register long a0 asm("a0") = x0, a1 asm("a1") = x1;
    register long a2 asm("a2") = x2, a3 asm("a3") = x3;
    register long a4 asm("a4") = 0x12345678, a5 asm("a5") = flags;
    register long a7 asm("a7") = n;
    asm volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                 "r"(a4), "r"(a5), "r"(a7) : "memory");
#endif
    return a0;
}

static long call(long n, long x0, long x1, long x2, long x3)
{
    return call_flags(n, x0, x1, x2, x3, 0);
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("VPOSITIONED FAIL ");out(s);out("\n");end(99);}}
static int eq(const char*a,const char*b,int n){for(int i=0;i<n;i++)if(a[i]!=b[i])return 0;return 1;}
static long open(const char*s,long flags){return call(56,-100,(long)s,flags,0600);}
static long pos(long fd){return call(62,fd,0,1,0);}
struct vec {void *base;unsigned long len;};
static long pread(long fd,void*b,long n,long at){struct vec v[3]={{(void*)1,0},{b,n>0?(unsigned long)n/2:0},{n>0?(char*)b+n/2:b,n>0?(unsigned long)n-n/2:(unsigned long)n}};return call(69,fd,(long)v,3,at);}
static long pwrite(long fd,const void*b,long n,long at){struct vec v[3]={{(void*)1,0},{(void*)b,n>0?(unsigned long)n/2:0},{n>0?(char*)b+n/2:(void*)b,n>0?(unsigned long)n-n/2:(unsigned long)n}};return call(70,fd,(long)v,3,at);}
static void checkpos(long fd,long n){require(pos(fd)==n,"shared offset unchanged");}
static char large[6000],readback[6000];
static struct vec empty[1024];
static void check_vector_v2(void)
{
    enum { PREADV2 = 286, PWRITEV2 = 287 };
    char bytes[8] = {0};
    long fd = open("/tmp/vector-v2", 0xc2);
    require(fd >= 0 && call(64, fd, (long)"abcdef", 6, 0) == 6
            && call(62, fd, 2, 0, 0) == 2, "v2 file and cursor setup");
    long twin = call(23, fd, 0, 0, 0);
    require(twin >= 0, "v2 duplicate");
    struct vec in = {bytes, 2}, out_vec = {(void *)"XY", 2};
    require(call_flags(PREADV2, fd, (long)&in, 1, 1, 1L << 32) == 2
            && eq(bytes, "bc", 2) && pos(twin) == 2, "v2 explicit read and int flag width");
    require(call(PREADV2, fd, (long)&in, 1, -1) == 2
            && eq(bytes, "cd", 2) && pos(twin) == 4, "v2 current read advances shared position");
    require(call(PWRITEV2, twin, (long)&out_vec, 1, 1) == 2 && pos(fd) == 4,
            "v2 explicit write preserves shared position");
    out_vec = (struct vec){(void *)"Z", 1};
    require(call(PWRITEV2, twin, (long)&out_vec, 1, -1) == 1 && pos(fd) == 5,
            "v2 current write advances shared position");
    require(pread(fd, bytes, 6, 0) == 6 && eq(bytes, "aXYdZf", 6), "v2 committed bytes");
    require(call_flags(PREADV2, twin, (long)&in, 1, -1, 8) == -95
            && call_flags(PWRITEV2, fd, (long)&out_vec, 1, 0, -1) == -95
            && call(PREADV2, twin, (long)&in, 1, -2) == -22
            && call(PWRITEV2, twin, (long)&out_vec, 1, -2) == -22
            && eq(bytes, "aXYdZf", 6) && pos(fd) == 5, "v2 errors preserve cursor and output");
    require(pread(fd, bytes, 6, 0) == 6 && eq(bytes, "aXYdZf", 6), "v2 flag errors preserve file");
    struct vec split[2] = {{(void *)"K", 1}, {(void *)1, 1}};
    require(call(PWRITEV2, twin, (long)split, 2, -1) == 1 && pos(fd) == 6,
            "v2 current short write advances only successful prefix");
    require(pread(fd, bytes, 6, 0) == 6 && eq(bytes, "aXYdZK", 6), "v2 short write bytes");
    require(call(57, twin, 0, 0, 0) == 0 && call(57, fd, 0, 0, 0) == 0,
            "v2 close file descriptors");

    int pipe_fds[2];
    require(call(59, (long)pipe_fds, 0, 0, 0) == 0, "v2 pipe");
    out_vec = (struct vec){(void *)"pq", 2};
    require(call(PWRITEV2, pipe_fds[1], (long)&out_vec, 1, 0) == -29
            && call(PWRITEV2, pipe_fds[1], (long)&out_vec, 1, -1) == 2
            && call(PREADV2, pipe_fds[0], (long)&in, 1, 0) == -29
            && call(PREADV2, pipe_fds[0], (long)&in, 1, -1) == 2
            && eq(bytes, "pq", 2), "v2 pipe dispatch and explicit ESPIPE");
    require(call(57, pipe_fds[1], 0, 0, 0) == 0
            && call(PREADV2, pipe_fds[0], (long)&in, 1, -1) == 0
            && call(57, pipe_fds[0], 0, 0, 0) == 0, "v2 pipe EOF and close");
    out("VPOSITIONED V2 explicit and current offset, failures and pipe OK\n");
}

__attribute__((noreturn))void _start(void){
 char b[32]={0};long fd=open("/tmp/vector-data",0xc2);require(fd==3,"create");require(call(64,fd,(long)"abcdef",6,0)==6&&call(62,fd,2,0,0)==2,"initial bytes/seek");
 long duplicate=call(23,fd,0,0,0);require(duplicate==4,"dup");require(pread(fd,b,3,1)==3&&eq(b,"bcd",3),"positioned read content");checkpos(fd,2);checkpos(duplicate,2);
 require(pwrite(duplicate,"XY",2,4)==2,"overwrite at explicit position");checkpos(fd,2);require(pread(fd,b,6,0)==6&&eq(b,"abcdXY",6),"write actual bytes");
 require(pwrite(fd,"!",1,10)==1&&pread(fd,b,11,0)==11&&eq(b,"abcdXY\0\0\0\0!",11),"sparse gap zero");checkpos(duplicate,2);
 long readonly=open("/tmp/vector-data",0);require(pwrite(readonly,"x",1,0)==-9,"read-only pwrite");
 long writeonly=open("/tmp/vector-data",1);require(pread(writeonly,b,1,0)==-9,"write-only pread");
 require(pread(-1,b,1,0)==-9&&pwrite(-1,"x",1,0)==-9,"bad fd");require(pread(-1,b,1,-1)==-22&&pwrite(-1,"x",1,-1)==-22,"negative offset before lookup");
 require(pread(fd,b,1,0x7fffffffffffffffL)==-22&&pwrite(fd,"x",1,0x7fffffffffffffffL)==-22,"signed offset plus count overflow");
 require(pread(fd,(void*)1,0,0x7fffffffffffffffL)==0&&pwrite(fd,(void*)1,0,0x7fffffffffffffffL)==0,"zero count at signed limit");
 require(pread(fd,b,-1,0)==-22&&pwrite(fd,"x",-1,0)==-22,"count exceeds ssize max");
 require(pread(fd,(void*)1,0,0)==0&&pwrite(fd,(void*)1,0,0)==0&&pread(fd,(void*)1,1,100)==0,"zero/EOF no buffer access");checkpos(fd,2);
 require(pread(fd,(void*)1,1,0)==-14&&pwrite(fd,(void*)1,1,0)==-14,"bad buffers");require(pread(fd,b,1,-1)==-22&&pwrite(fd,"x",1,-1)==-22,"negative offset");checkpos(fd,2);
 long dir=open("/tmp",0x10000);require(pread(dir,b,1,0)==-21,"directory pread");call(57,dir,0,0,0);
 int pipe[2];require(call(59,(long)pipe,0,0,0)==0,"pipe");require(pread(pipe[0],b,1,0)==-29&&pwrite(pipe[1],"x",1,0)==-29&&pread(pipe[1],b,0,0)==-29&&pwrite(pipe[0],"x",0,0)==-29,"pipe capability before mode");
 require(call(64,pipe[1],(long)"z",1,0)==1&&pread(pipe[0],b,1,0)==-29&&call(63,pipe[0],(long)b,1,0)==1&&b[0]=='z',"ESPIPE leaves bytes untouched");call(57,pipe[0],0,0,0);call(57,pipe[1],0,0,0);
 long append=open("/tmp/vector-data",0x401);require(append>=0&&call(62,append,1,0,0)==1&&pwrite(append,"A",1,0)==1,"Linux append override");checkpos(append,1);require(pread(fd,b,12,0)==12&&b[0]=='a'&&b[11]=='A',"append wrote at EOF");call(57,append,0,0,0);
 long disk=open("/sample.bin",0);require(pread(disk,b,3,2)==3&&eq(b,"cde",3),"real disk read_at");checkpos(disk,0);call(57,disk,0,0,0);
 out("VPOSITIONED bytes/offset/mode/stream/append/disk OK\n");
 long memory=call(222,0,8192,3,0x22);require(memory>0&&call(226,memory+4096,4096,0,0)==0,"fault boundary");unsigned char*tail=(void*)(memory+4096-2);tail[0]=0x55;tail[1]=0x66;
 require(call(69,fd,(long)&(struct vec){tail,4},1,0)==-14&&tail[0]==0x55&&tail[1]==0x66,"read preflight no partial output");
 require(call(70,fd,(long)&(struct vec){tail,4},1,0)==-14&&pread(fd,b,4,0)==4&&eq(b,"abcd",4),"write copyin before mutation");checkpos(fd,2);require(call(215,memory,8192,0,0)==0,"unmap");
 for(int i=0;i<6000;i++)large[i]='q';long largefd=open("/tmp/vector-large",0xc2);require(largefd>=0,"large create");require(pwrite(largefd,large,6000,0)==4096,"bounded short write");checkpos(largefd,0);require(pread(largefd,readback,6000,0)==4096&&eq(large,readback,4096),"bounded short read");call(57,largefd,0,0,0);
 struct vec v[2]={{b,1},{(void*)1,1}};
 require(call(69,fd,(long)v,2,0)==1&&b[0]=='a',"read prefix before later fault");
 v[0]=(struct vec){"Z",1};require(call(70,fd,(long)v,2,0)==1&&pread(fd,b,2,0)==2&&eq(b,"Zb",2),"write prefix before later fault");
 require(call(69,fd,1,0,0)==0&&call(70,fd,1,0,0)==0,"empty vector ignores table");
 require(call(69,fd,1,1025,0)==-22&&call(70,fd,1,-1,0)==-22,"iov count limit");
 require(call(69,fd,1,1,0)==-14&&call(70,fd,1,1,0)==-14,"invalid iov table");
 v[0]=(struct vec){b,0x7fffffffffffffffUL};v[1]=(struct vec){b,1};
 require(call(69,fd,(long)v,2,0)==-22&&call(70,fd,(long)v,2,0)==-22,"sum exceeds ssize max");
 struct vec alias[2]={{&alias[1],8},{b,2}};
 require(call(69,fd,(long)alias,2,0)==10&&eq((char*)&alias[1],"ZbcdXY",6)&&b[0]==0&&b[1]==0,"snapshot table before output alias");
 require(call(69,fd,(long)empty,1024,0)==0&&call(70,fd,(long)empty,1024,0)==0,"maximum empty vector count");
 checkpos(fd,2);
 out("VPOSITIONED fault rollback and bounded short IO OK\n");
 long child=call(220,17,0,0,0);require(child>=0,"fork");if(!child){require(pwrite(duplicate,"K",1,0)==1&&pread(fd,b,1,0)==1&&b[0]=='K',"child positioned IO");checkpos(fd,2);end(0);}int status;require(call(260,child,(long)&status,0,0)==child&&status==0,"reap child");checkpos(fd,2);require(pread(fd,b,1,0)==1&&b[0]=='K',"shared file content across fork");
 out("VPOSITIONED fork shared description invariants OK\n");
 check_vector_v2();
 out("VPOSITIONED PROBE COMPLETE\n");end(0);
}
