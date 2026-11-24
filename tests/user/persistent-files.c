/* Original cross-program filesystem probe, not a scored upstream testcase. */
typedef unsigned long word;
static long call(long number,long x0,long x1,long x2,long x3) {
    register long a0 __asm__("a0")=x0;
    register long a1 __asm__("a1")=x1;
    register long a2 __asm__("a2")=x2;
    register long a3 __asm__("a3")=x3;
    register long a4 __asm__("a4")=0;
    register long a5 __asm__("a5")=0;
    register long a7 __asm__("a7")=number;
    __asm__ volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");
    return a0;
}
static void out(const char *s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn)) static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char *s){if(!ok){out("PERSIST FAIL ");out(s);out("\n");end(99);}}
static long open(const char *s,long f){return call(56,-100,(long)s,f,0600);}
static int same(const char *a,const char *b,int n){for(int i=0;i<n;++i)if(a[i]!=b[i])return 0;return 1;}
struct payload {word dev,inode;char bytes[8];};
__attribute__((noreturn)) void _start(void) {
    word stat[16];
#if STAGE == 1
    require(call(34,-100,(long)"/persistent",0700,0)==0,"mkdir in root");
    long fd=open("/persistent/shared",0xc2);
    require(fd==3 && call(80,fd,(long)stat,0,0)==0,"create/stat");
    struct payload p={stat[0],stat[1],{'d','u','r','a','b','l','e','!'}};
    require(call(64,fd,(long)&p,sizeof(p),0)==sizeof(p),"write payload");
    require(call(57,fd,0,0,0)==0,"close creator");
    /* Leave an FD deliberately open: family exit must close it, not the FS. */
    require(open("/persistent/shared",0)==3,"exit with open fd");
    out("PERSIST creator wrote real bytes and inode; leaving file for next program\n");
#else
    long fd=open("/persistent/shared",2);
    struct payload p;
    require(fd==3 && call(63,fd,(long)&p,sizeof(p),0)==sizeof(p),"next program read");
    require(call(80,fd,(long)stat,0,0)==0 && stat[0]==p.dev && stat[1]==p.inode && same(p.bytes,"durable!",8),"same identity and bytes");
    require(call(35,-100,(long)"/persistent/shared",0,0)==0,"unlink from next program");
    require(call(62,fd,16,0,0)==16 && call(63,fd,(long)p.bytes,8,0)==8 && same(p.bytes,"durable!",8),"old open inode survives");
    require(open("/persistent/shared",0)==-2 && call(57,fd,0,0,0)==0,"last close");
    require(call(35,-100,(long)"/persistent",0x200,0)==0,"rmdir new root directory");
    long lower=open("/sample.bin",0);
    char b[4];
    require(lower==3 && call(63,lower,(long)b,4,0)==4 && same(b,"disk",4),"unchanged lower bytes");
    require(open("/sample.bin",2)==-30 && call(35,-100,(long)"/sample.bin",0,0)==-30,"lower mutation rejected");
    /* Retained data must be reclaimed only at the explicit namespace end. */
    long left=open("/left-at-shutdown",0xc2);
    require(left==4 && call(64,left,(long)"held",4,0)==4,"retained shutdown data");
    out("PERSIST verifier read prior inode/bytes, unlinked, preserved lower and left RAM state\n");
#endif
    end(0);
}
