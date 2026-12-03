/* Original raw-ABI IPC probe: data, blocking, EOF, flags and default SIGPIPE. */
typedef unsigned long word;
static long call(long number, long x0, long x1, long x2, long x3) {
#if defined(__loongarch__)
    register long a0 __asm__("$a0") = x0, a1 __asm__("$a1") = x1;
    register long a2 __asm__("$a2") = x2, a3 __asm__("$a3") = x3;
    register long a4 __asm__("$a4") = 0, a5 __asm__("$a5") = 0;
    register long a7 __asm__("$a7") = number;
    __asm__ volatile("syscall 0" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                     "r"(a4), "r"(a5), "r"(a7) : "memory");
#else
    register long a0 __asm__("a0") = x0, a1 __asm__("a1") = x1;
    register long a2 __asm__("a2") = x2, a3 __asm__("a3") = x3;
    register long a4 __asm__("a4") = 0, a5 __asm__("a5") = 0;
    register long a7 __asm__("a7") = number;
    __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3),
                     "r"(a4), "r"(a5), "r"(a7) : "memory");
#endif
    return a0;
}
static void out(const char *s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn)) static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char *s){if(!ok){out("PIPE FAIL ");out(s);out("\n");end(99);}}
static unsigned char data[8192], buffer[8192];
static int p[2];
struct iov {word base,length;};
__attribute__((noreturn)) void _start(void){
    require(call(59,(long)p,0,0,0)==0 && p[0]==3 && p[1]==4,"create pair");
#ifdef DEADLOCK
    out("PIPE deliberate all-blocked read begins\n");
    call(63,p[0],(long)buffer,1,0);
    require(0,"deadlock incorrectly resumed");
#else
    require(call(57,p[0],0,0,0)==0 && call(57,p[1],0,0,0)==0,"close initial pair");
    require(call(59,0x80200000,0,0,0)==-14 && call(59,(long)p,1,0,0)==-22,"creation validation");
    require(call(59,(long)p,0x80800,0,0)==0 && p[0]==3 && p[1]==4,"failed create did not consume fds");
    require(call(63,p[0],(long)buffer,1,0)==-11 && call(63,p[0],1,0,0)==0,"nonblock empty/zero read");
    require(call(64,p[0],(long)"x",1,0)==-9 && call(63,p[1],(long)buffer,1,0)==-9,"directions");
    require(call(62,p[0],0,0,0)==-29,"unseekable");
    word a[16],b[16];
    require(call(80,p[0],(long)a,0,0)==0 && call(80,p[1],(long)b,0,0)==0 && a[0]==b[0] && a[1]==b[1] && (a[2]&0xf000)==0x1000,"fifo identity");
    require(call(64,p[1],(long)"abc",3,0)==3 && call(63,p[0],0x80200000,3,0)==-14,"bad read pointer");
    require(call(63,p[0],(long)buffer,3,0)==3 && buffer[0]=='a' && buffer[2]=='c',"bad read preserved bytes");
    struct iov v[2]={{(word)"xy",2},{0x80200000,1}};
    require(call(66,p[1],(long)v,2,0)==2 && call(63,p[0],(long)buffer,2,0)==2 && buffer[0]=='x' && buffer[1]=='y',"vector prefix fault");
    for(int i=0;i<8192;++i)data[i]= i<4096 ? 'F':'W';
    long cap=call(25,p[0],1032,0,0);require(cap>=4096 && (cap%4096)==0,"F_GETPIPE_SZ");
    for(long filled=0;filled<cap;filled+=4096)require(call(64,p[1],(long)data,4096,0)==4096,"fill pipe");
    require(call(64,p[1],(long)"x",1,0)==-11,"full nonblock");
    require(call(63,p[0],(long)buffer,2,0)==2,"free two bytes");
    v[0].base=(word)"ab";v[0].length=2;v[1].base=(word)"c";v[1].length=1;
    require(call(66,p[1],(long)v,2,0)==-11,"PIPE_BUF vector atomicity");
    require(call(64,p[1],(long)data,8192,0)==2,"large write short prefix");
    for(long drained=0;drained<cap;drained+=4096){
        require(call(63,p[0],(long)buffer,4096,0)==4096,"drain wrapped ring");
        for(int i=0;i<4096;++i)require(buffer[i]=='F',"atomic failure modified ring");
    }
    long copy=call(23,p[1],0,0,0);
    require(copy==5 && call(57,p[1],0,0,0)==0 && call(63,p[0],(long)buffer,1,0)==-11,"dup writer still live");
    require(call(57,copy,0,0,0)==0 && call(63,p[0],1,1,0)==0 && call(57,p[0],0,0,0)==0,"last writer EOF");
    out("PIPE flags/bytes/atomicity/rollback/last-close OK\n");

    require(call(59,(long)p,0,0,0)==0,"blocking setup pair");
    for(long filled=0;filled<cap;filled+=4096)require(call(64,p[1],(long)data,4096,0)==4096,"blocking setup");
    long child=call(220,17,0,0,0);require(child>=0,"fork writer test");
    if(child==0){
        call(57,p[1],0,0,0);
        for(long got=0;got<cap;){long rem=cap-got;long n=call(63,p[0],(long)buffer,rem>257?257:rem,0);require(n>0,"blocking read phase 0");for(int i=0;i<n;++i)require(buffer[i]=='F',"ordered cross-process phase 0");got+=n;}
        for(long got=0;got<4096;){long rem=4096-got;long n=call(63,p[0],(long)buffer,rem>257?257:rem,0);require(n>0,"blocking read phase 1");for(int i=0;i<n;++i)require(buffer[i]=='W',"ordered cross-process phase 1");got+=n;}
        require(call(63,p[0],(long)buffer,1,0)==0,"child EOF");end(7);
    }
    require(call(57,p[0],0,0,0)==0 && call(64,p[1],(long)(data+4096),4096,0)==4096,"blocked atomic write wakes");
    require(call(57,p[1],0,0,0)==0,"close blocking writer");
    int status=0;require(call(260,child,(long)&status,0,0)==child && status==(7<<8),"wait data child");
    out("PIPE blocking fork transfer and EOF OK\n");

    require(call(59,(long)p,0,0,0)==0,"reader wake setup");
    child=call(220,17,0,0,0);require(child>=0,"fork reader");
    if(child==0){
        call(57,p[1],0,0,0);
        require(call(63,p[0],(long)buffer,4,0)==4 && buffer[0]=='w' && buffer[3]=='e',"blocked reader gets data");
        require(call(63,p[0],(long)buffer,1,0)==0,"blocked reader gets final EOF");end(9);
    }
    require(call(57,p[0],0,0,0)==0 && call(64,p[1],(long)"wake",4,0)==4,"write wakes reader");
    call(57,p[1],0,0,0);
    require(call(260,child,(long)&status,0,0)==child && status==(9<<8),"reader child wait");
    out("PIPE blocked reader wakeup OK\n");

    int start[2],ack[2];
    require(call(59,(long)start,0,0,0)==0 && call(59,(long)ack,0x800,0,0)==0,"fairness setup");
    child=call(220,17,0,0,0);require(child>=0,"fork fairness child");
    if(child==0){
        call(57,start[1],0,0,0);call(57,ack[0],0,0,0);
        require(call(63,start[0],(long)buffer,1,0)==1,"fairness child starts");
        require(call(64,ack[1],(long)"K",1,0)==1,"fairness child acknowledges");end(11);
    }
    call(57,start[0],0,0,0);call(57,ack[1],0,0,0);
    require(call(64,start[1],(long)"A",1,0)==1,"fairness start");
    for(int i=0;i<64;++i)require(call(80,1,(long)a,0,0)==0,"completed call quantum");
    require(call(63,ack[0],(long)buffer,1,0)==1 && buffer[0]=='K',"completed calls must not starve ready peer");
    require(call(260,child,(long)&status,0,0)==child && status==(11<<8),"fairness child wait");
    call(57,start[1],0,0,0);call(57,ack[0],0,0,0);
    out("PIPE bounded completed-call fairness OK\n");

    require(call(59,(long)p,0,0,0)==0 && call(57,p[0],0,0,0)==0,"broken setup");
    child=call(220,17,0,0,0);require(child>=0,"fork signal child");
    if(child==0){call(64,p[1],(long)"x",1,0);require(0,"default SIGPIPE returned");}
    call(57,p[1],0,0,0);
    require(call(260,child,(long)&status,0,0)==child && status==13,"SIGPIPE wait status");
    long ids[256];int count=0;while(count<252){long fd=call(23,1,0,0,0);require(fd>=0,"fill fd table");ids[count++]=fd;}
    require(call(59,(long)p,0,0,0)==-24,"atomic pair needs two slots");
    long last=call(23,1,0,0,0);require(last==255,"failed pair left last slot free");call(57,last,0,0,0);
    for(int i=0;i<count;++i)call(57,ids[i],0,0,0);
    require(call(59,(long)p,0,0,0)==0 && p[0]==3 && p[1]==4,"pair reuse");
    call(57,p[0],0,0,0);call(57,p[1],0,0,0);
    out("PIPE SIGPIPE/pair-allocation/reuse OK\nPIPE PROBE COMPLETE\n");end(0);
#endif
}
