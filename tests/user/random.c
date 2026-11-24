/* Original raw RV64 random API probe: no random bytes are printed. */
static long call(long n,long x0,long x1,long x2,long x3,long x4,long x5){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;
 register long a3 asm("a3")=x3;register long a4 asm("a4")=x4;register long a5 asm("a5")=x5;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0,0,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("RANDOM FAIL ");out(s);out("\n");end(99);}}
static long rng(void*b,long n,long flags){return call(278,(long)b,n,flags,0,0,0);}
static void fill(unsigned char*b,long n,unsigned char v){for(long i=0;i<n;++i)b[i]=v;}
static int different(const unsigned char*a,const unsigned char*b,long n){for(long i=0;i<n;++i)if(a[i]!=b[i])return 1;return 0;}
static unsigned char buf[8192],peer[256];
__attribute__((noreturn))void _start(void){
#if MODE == 1
 fill(buf,256,0xa5);require(rng(buf,16,1)==-11&&buf[0]==0xa5,"unseeded NONBLOCK no bytes");
 require(rng(buf,16,4)==-95,"no insecure fallback");require(rng((void*)-1,0,8)==-22,"flags before readiness");
 long child=call(220,17,0,0,0,0,0);require(child>=0,"unseeded fork");if(!child){rng(buf,16,0);end(99);}
 require(call(129,child,9,0,0,0,0)==0,"kill unseeded blocking read");int status=0;
 require(call(260,child,(long)&status,0,0,0,0)==child&&status==9,"blocked read cleanup");
 out("RANDOM unseeded nonblock/wait/kill OK\n");end(0);
#elif MODE == 2
 out("RANDOM unseeded blocking request entered\n");rng(buf,16,0);out("RANDOM FAIL unseeded blocking request returned\n");end(99);
#elif MODE == 3
 require(rng(buf,16,1)==-11,"unseeded after-timeout policy");out("RANDOM recovery after unseeded timeout OK\n");end(0);
#else
 fill(buf,8192,0xa5);require(rng(buf,256,0)==256&&buf[256]==0xa5,"full small bounded read");
 for(long i=0;i<256;++i)peer[i]=buf[i];require(rng(buf,256,0)==256&&different(buf,peer,256),"stream advances");
 for(long f=0;f<=7;++f){long n=rng(buf,16,f);require(n==((f&6)==6?-22:16),"seeded flags");}
 require(rng((void*)-1,0,0)==0&&rng((void*)-1,16,8)==-22,"zero length/unknown flags");
 require(rng(0,16,0)==-14&&rng((void*)0x80200000UL,16,0)==-14&&rng(buf,-1,0)==-14,"bad pointer/kernel/range overflow");
 fill(buf,8192,0xa5);require(rng(buf,8192,0)==256&&buf[256]==0xa5,"large read bounded short completion");
 long p=call(222,0,8192,3,0x22,-1,0);require(p>0,"map writable pair");unsigned char*q=(void*)p;
 fill(q,8192,0xa5);require(rng(q+4090,100,0)==100&&q[4089]==0xa5&&q[4190]==0xa5,"valid cross-page full read");
 require(call(215,p+4096,4096,0,0,0,0)==0,"unmap tail");fill(q+4080,16,0xa5);
 require(rng(q+4090,20,0)==6&&q[4089]==0xa5,"partial fault keeps real written prefix");
 require(call(226,p,4096,1,0,0,0)==0&&rng(q,16,0)==-14,"read-only page rejected");
 require(call(226,p,4096,0,0,0,0)==0&&rng(q,16,0)==-14,"no-access reservation rejected");call(215,p,4096,0,0,0,0);
 int fds[2];require(call(59,(long)fds,0,0,0,0,0)==0,"fork comparison pipe");
 long child=call(220,17,0,0,0,0,0);require(child>=0,"fork stream");
 if(!child){require(rng(peer,64,0)==64&&call(64,fds[1],(long)peer,64,0,0,0)==64,"child stream");end(7);}
 require(rng(buf,64,0)==64&&call(63,fds[0],(long)peer,64,0,0,0)==64&&different(buf,peer,64),"fork does not clone random state");
 int status=0;require(call(260,child,(long)&status,0,0,0,0)==child&&status==(7<<8),"fork wait");call(57,fds[0],0,0,0,0,0);call(57,fds[1],0,0,0,0,0);
 long count=0;while(call(23,1,0,0,0,0,0)>=0)++count;require(count==125,"fill FD table");
 require(rng(buf,64,0)==64,"random read needs no free descriptor");for(long fd=3;fd<128;++fd)call(57,fd,0,0,0,0,0);
 out("RANDOM flags/small/short/fault/fork/no-fd OK\n");out("RANDOM PROBE COMPLETE\n");end(0);
#endif
}
