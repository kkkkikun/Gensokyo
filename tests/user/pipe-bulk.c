// Freestanding test on a new ext4 image. No contest disk is mounted.
#ifdef __riscv
#define REG(x) #x
#define TRAP "ecall"
#else
#define REG(x) "$" #x
#define TRAP "syscall 0"
#endif
// Both ABIs take the syscall number in a7 and return the result in a0.
// The compiler must publish all buffer writes before crossing the trap.
static long call6(long n,long a,long b,long c,long d,long e,long f) {
    register long r0 asm(REG(a0))=a, r1 asm(REG(a1))=b, r2 asm(REG(a2))=c;
    register long r3 asm(REG(a3))=d, r4 asm(REG(a4))=e;
    register long r5 asm(REG(a5))=f, r7 asm(REG(a7))=n;
    asm volatile(TRAP:"+r"(r0):"r"(r1),"r"(r2),"r"(r3),"r"(r4),"r"(r5),"r"(r7):"memory");
    return r0;
}
#define call(n,a,b,c,d) call6(n,a,b,c,d,0,0)
static void out(const char *s) {
    long n=0;
    while(s[n]) ++n;
    call(64,1,(long)s,n,0);
}
#define CHECK(x) do { if(!(x)) {out("BULK FAIL " #x "\n");call(93,1,0,0,0);for(;;){}} } while(0)
enum { N=65536, OFFSET=128, ROUNDS=1024 };
static unsigned char src[N] __attribute__((aligned(4096)));
// Use a fresh private mapping. Later replace one interior page at
// the same address without changing the receiving buffer pointer.
static long map(long base,long length) {
    return call6(222,base,length,3,0x22 | (base ? 0x10 : 0),-1,0);
}

static unsigned char value(int i,int round) {
    return (i * 37 + i / 4096 + (i == 8193 ? round / 31 : 0)) & 255;
}

static void transfer(int fd,unsigned char *buf,int len,int write) {
    while(len) {
        long n=call(write ? 64 : 63,fd,(long)buf,len,0);
        CHECK(n>0 && n<=len);
        len-=n;
        buf+=n;
    }
}

#ifdef MEASURE
// Separate fixed-work measurements from the exhaustive comparison.
// The writer may be one pipe capacity ahead at a phase boundary.
static long now(void) {
    long ts[2];
    CHECK(call(113,1,(long)ts,0,0)==0);
    return ts[0]*1000000+ts[1]/1000;
}
static void report(long us) {
    char buf[32];
    int i=31;
    buf[i]=0;
    do {
        buf[--i]='0'+us%10;
        us/=10;
    } while(us);
    out(buf+i);
    out(" us\n");
}
enum { SAMPLES=1024 };
static void sample(int fd,unsigned char *p,int write) {
    long elapsed[3];
    for(int phase=0;phase<3;phase++) {
        long start=now();
        int pages=phase==0 ? 0 : phase==1 ? 1 : 16;
        for(int r=0;r<SAMPLES;r++) {
            if(write)
                for(int i=0;i<pages;i++) p[i*4096]=(r+i)&255;
            transfer(fd,p,N,write);
            if(!write) {
                if(phase==0) CHECK(p[8193]==value(8193,0));
                for(int i=0;i<pages;i++) CHECK(p[i*4096]==((r+i)&255));
            }
        }
        elapsed[phase]=now()-start;
    }
    if(!write) {
        out("BULK unchanged "); report(elapsed[0]);
        out("BULK one page "); report(elapsed[1]);
        out("BULK all pages "); report(elapsed[2]);
    }
}

#endif

#ifndef MEASURE
// An O_RDWR named FIFO has both capabilities. Exercise the vector
// syscall too, so success cannot depend on the single-byte fast path.
static void check_fifo(void) {
    const char *path="/tmp/dispatch.fifo";
    char bytes[3]={0};
    long iov[]={ (long)"b",1,(long)"c",1 };
    CHECK(call(33,-100,(long)path,010600,0)==0);
    long fd=call(56,-100,(long)path,2|04000,0);
    CHECK(fd>=0);
    CHECK(call(64,fd,(long)"a",1,0)==1);
    CHECK(call(66,fd,(long)iov,2,0)==2);
    CHECK(call(63,fd,(long)bytes,3,0)==3);
    CHECK(bytes[0]=='a' && bytes[1]=='b' && bytes[2]=='c');
    long ro=call(56,-100,(long)path,04000,0);
    CHECK(ro>=0 && call(66,ro,(long)iov,2,0)==-9);
    CHECK(call(57,ro,0,0,0)==0);
    CHECK(call(57,fd,0,0,0)==0);
    CHECK(call(35,-100,(long)path,0,0)==0);
    out("FIFO PASS\n");
}
#endif

void _start(void) {
#ifndef MEASURE
    check_fifo();
#endif
    int fd[2],status=-1;
    CHECK(call(59,(long)fd,0,0,0)==0);
    long pid=call(220,17,0,0,0);
    CHECK(pid>=0);
    if (!pid) {
        call(57,fd[0],0,0,0);
        for(int i=0;i<N;i++) src[i]=value(i,0);
#ifdef MEASURE
        sample(fd[1],src,1);
#else
        for(int r=0;r<ROUNDS;r++) {
            if(r%31==0) src[8193]=value(8193,r);
            transfer(fd[1],src,N,1);
        }
        transfer(fd[1],src,513,1);
#endif
        call(93,0,0,0,0);
        for(;;){}
    }
    call(57,fd[1],0,0,0);
    long base=map(0,N+4096);
    CHECK(base>0);
    unsigned char *p=(unsigned char *)base+OFFSET;
    p[-1]=99;
    p[N]=77;
#ifdef MEASURE
    sample(fd[0],p,0);
    CHECK(p[-1]==99 && p[N]==77);
#else
    for(int r=0;r<ROUNDS;r++) {
        if(r%67==9) CHECK(call(233,base+8192,4096,4,0)==0);
        if(r%103==11) {
            CHECK(call(215,base+12288,4096,0,0)==0);
            CHECK(map(base+12288,4096)==base+12288);
        }
        if(r%19==0) p[17000]^=255;
        transfer(fd[0],p,N,0);
        CHECK(p[-1]==99 && p[N]==77);
        for(int i=0;i<N;i++) CHECK(p[i]==value(i,r));
    }
    transfer(fd[0],p,17,0);
    transfer(fd[0],p+17,496,0);
    for(int i=0;i<513;i++) CHECK(p[i]==value(i,ROUNDS-1));
#endif
    CHECK(call(63,fd[0],(long)p,1,0)==0);
    CHECK(call(260,pid,(long)&status,0,0)==pid && status==0);
    out("BULK PASS\n");
    call(93,0,0,0,0);
    for(;;){}
}
