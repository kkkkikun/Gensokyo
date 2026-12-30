// Freestanding test on a new ext4 image. No contest disk is mounted.
#ifdef __riscv
#define REG(x) #x
#define TRAP "ecall"
#else
#define REG(x) "$" #x
#define TRAP "syscall 0"
#endif
// Both ABIs take the syscall number in a7 and return the result in a0.
// The compiler must publish all path writes before crossing the trap.
static long call(long n,long a,long b,long c,long d) {
    register long r0 asm(REG(a0))=a, r1 asm(REG(a1))=b, r2 asm(REG(a2))=c;
    register long r3 asm(REG(a3))=d, r7 asm(REG(a7))=n;
    asm volatile(TRAP:"+r"(r0):"r"(r1),"r"(r2),"r"(r3),"r"(r7):"memory");
    return r0;
}
static void out(const char *s) {
    long n=0;
    while(s[n]) ++n;
    call(64,1,(long)s,n,0);
}
#define CHECK(x) do { if(!(x)) {out("PATH FAIL " #x "\n");call(93,1,0,0,0);for(;;){}} } while(0)
static char buf[12288] __attribute__((aligned(4096)));
static char parent[140];
static long at(long nr,char *s,long flags){return call(nr,-100,(long)s,flags,0755);}
static char *path(int n,int i,int a) {
    char *s=buf+a;
    for(int j=0;j<n;j++) s[j]=parent[j];
    s[n-1]='/';
    int len=1+i%7;
    for(int j=0;j<len;j++)s[n+j]='A'+i/7;
    s[n+len]=0;
    s[n+len+1]='/';
    return s;
}
void _start(void) {
    // Sweep the entire cached prefix range, all word alignments, and
    // lengths 1..7. Poison the byte after NUL. Change the backing page,
    // split the name or prefix, and interrupt a run with failed lookups.
    for(int n=8;n<=128;n++){
        for(int j=0;j<n-1;j++)parent[j]=j<5?"/tmp/"[j]:'p';
        parent[n-1]=0;
        CHECK(at(34,parent,0755)==0);
        for(int i=0;i<112;i++){
            long fd=at(56,path(n,i,i%8),0xc2);
            CHECK(fd>=0);
            CHECK(call(57,fd,0,0,0)==0);
        }
        CHECK(at(56,path(n,7,4),0xc2)==-17);
        for(int i=0;i<112;i++) {
            int a=i%8;
            if(i==20)a=4096-n-3;
            if(i==33)a=4096-n/2;
            if(i>33 && i<72)a+=8192;
            char *s=path(n,i,a);
            if(i==49) {
                s[n+1]='X';s[n+2]=0;
                CHECK(at(35,s,0)==-2);
                s=path(n,i,a);
            }
            if(i==63) {
                s[n-2]='z';
                CHECK(at(35,s,0)==-2);
                s=path(n,i,a);
            }
            CHECK(at(35,s,0)==0);
            if(i==75)CHECK(at(35,s,0)==-2);
        }
        CHECK(at(35,parent,0x200)==0);
    }
    // Rotate among siblings. An fd to a detached file must stay usable
    // even after recreating the same path in a new directory generation.
    CHECK(at(34,"/tmp/table",0755)==0);
    for(int i=0;i<4;i++) {
        char s[]="/tmp/table/a";s[11]+=i;
        CHECK(at(34,s,0755)==0);
    }
    for(int i=0;i<112;i++) {
        char s[]="/tmp/table/a/A";s[11]+=i%4;s[13]+=i/4;
        long fd=at(56,s,0xc2);
        CHECK(fd>=0);
        CHECK(call(57,fd,0,0,0)==0);
    }
    for(int i=0;i<112;i++) {
        char s[]="/tmp/table/a/A";s[11]+=i%4;s[13]+=i/4;
        CHECK(at(35,s,0)==0);
    }
    char data = 'Q', observed = 0;
    long held = at(56,"/tmp/table/a/hold",0xc2);
    CHECK(held >= 0);
    CHECK(call(64,held,(long)&data,1,0) == 1);
    CHECK(at(35,"/tmp/table/a/hold",0) == 0);
    CHECK(at(35,"/tmp/table/a",0x200) == 0);
    CHECK(at(34,"/tmp/table/a",0755) == 0);
    long fresh = at(56,"/tmp/table/a/hold",0xc2);
    CHECK(fresh >= 0);
    CHECK(call(63,fresh,(long)&observed,1,0) == 0);
    CHECK(call(62,held,0,0,0) == 0);
    CHECK(call(63,held,(long)&observed,1,0) == 1 && observed == data);
    CHECK(call(57,fresh,0,0,0) == 0);
    CHECK(call(57,held,0,0,0) == 0);
    out("PATH PASS\n");
    call(93,0,0,0,0);
    for(;;){}
}
