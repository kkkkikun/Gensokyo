/* Original raw-ABI file lifecycle probe, not an upstream LTP/basic score. */
typedef unsigned long word;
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
static void out(const char *p) { long n=0; while(p[n]) ++n; call(64,1,(long)p,n,0); }
__attribute__((noreturn)) static void end(long status) { call(93,status,0,0,0); for(;;){} }
static void require(int ok, const char *message) { if(!ok){out(message);end(99);} }
static int equal(const char *a,const char *b) { while(*a && *a==*b){++a;++b;} return *a==*b; }
static long openat(long fd,const char *p,long flags) {return call(56,fd,(long)p,flags,0);}
static int read_one(long fd,char expected) {char byte=0;return call(63,fd,(long)&byte,1,0)==1 && byte==expected;}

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
    long ids[128]; int count=0;
    while(count<128){long n=call(23,1,0,0,0);if(n==-24)break;require(n>=3,"FD FAIL exhaust dup\n");ids[count++]=n;}
    require(count==125,"FD FAIL descriptor capacity\n");
    for(int i=0;i<count;++i)require(call(57,ids[i],0,0,0)==0,"FD FAIL exhaust cleanup\n");
    require(call(23,1,0,0,0)==3 && call(57,3,0,0,0)==0,"FD FAIL descriptor reuse\n");
    out("FD capacity/reuse and invalid targets OK\n");
    out("FD PROBE COMPLETE\n");
    end(0);
}
