/* Original raw RV64/LA64 NOFILE probe: actual descriptor effects and error order. */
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
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("NOFILE FAIL ");out(s);out("\n");end(99);}}
struct limit{unsigned long soft,hard;};static struct limit observed;
static long limits(long pid,struct limit*next,struct limit*old){return call(261,pid,7,(long)next,(long)old);}
static void set(unsigned long soft,unsigned long hard){struct limit n={soft,hard};require(limits(0,&n,0)==0,"set current limits");}
static void check(long pid,unsigned long soft,unsigned long hard){require(limits(pid,0,&observed)==0&&observed.soft==soft&&observed.hard==hard,"read actual limits");}
static long open(const char*s,long flags){return call(56,-100,(long)s,flags,0600);}
static long ctl(long fd,long command,long value){return call(25,fd,command,value,0);}
static long fork(void){long n=call(220,17,0,0,0);require(n>=0,"fork");return n;}
static void waitfor(long p,int code){int s=0;require(call(260,p,(long)&s,0,0)==p&&s==code,"wait");}
__attribute__((noreturn))void _start(void){
 check(0,256,256);require(call(163,7,(long)&observed,0,0)==0&&observed.soft==256,"raw getrlimit");
 struct limit next={6,256};require(call(164,7,(long)&next,0,0)==0,"raw setrlimit");check(0,6,256);
 require(call(163,7,0,0,0)==-14&&call(163,99,0,0,0)==-22&&call(164,7,0,0,0)==-14,"direct ABI null/error order");
 set(256,256);long fd=open("/tmp/nofile-data",0xc2);require(fd==3,"create retained file");
 require(call(64,fd,(long)"keep",4,0)==4&&call(24,fd,200,0,0)==200,"high FD setup");call(57,fd,0,0,0);
 set(3,256);check(0,3,256);char b[8]={0};require(call(62,200,0,0,0)==0&&call(63,200,(long)b,4,0)==4&&b[0]=='k'&&b[3]=='p',"existing high fd remains usable");
 require(open("/tmp/nofile-new",0xc2)==-24&&open("/tmp/nofile-data",0x202)==-24,"EMFILE no create/truncate");
 require(call(23,200,0,0,0)==-24&&call(24,0,200,0,0)==-9,"dup full and high-target rejection");
 require(ctl(200,0,3)==-22&&ctl(999,0,3)==-9,"fcntl min and old-fd precedence");
 int pair[2]={-7,-8};require(call(59,(long)pair,0,0,0)==-24&&pair[0]==-7&&pair[1]==-8,"pipe cap failure unchanged");
 set(6,256);require(open("/tmp/nofile-new",0)==-2,"failed create did not publish inode");
 require(call(62,200,0,0,0)==0&&call(63,200,(long)b,4,0)==4&&b[0]=='k',"failed truncate kept file bytes");
 require(ctl(200,0,0x100000003L)==3,"fcntl unsigned-int minimum width");call(57,3,0,0,0);
 set(4,256);require(call(59,(long)pair,0,0,0)==-24,"one free fd cannot publish pair");require(call(23,200,0,0,0)==3,"pair rollback left slot free");call(57,3,0,0,0);
 set(5,256);require(call(59,(long)pair,0,0,0)==0&&pair[0]==3&&pair[1]==4,"pair within bound");call(57,3,0,0,0);call(57,4,0,0,0);
 require(call(57,2,0,0,0)==0,"close low hole");set(3,256);require(call(23,200,0,0,0)==2,"numeric bound permits hole despite high descriptor");
 set(0,0);check(0,0,0);require(call(23,1,0,0,0)==-24&&ctl(1,0,0)==-22,"zero limit distinguishes dup and fcntl");
 unsigned char random[16];require(call(278,(long)random,16,0,0)==16,"no FD needed at zero limit");set(6,256);
 out("NOFILE descriptor bounds/high-fd/pair/open rollback OK\n");
 next=(struct limit){7,256};require(limits(0,&next,(void*)1)==-14,"copyout EFAULT");check(0,7,256);
 next=(struct limit){9,8};require(limits(0,&next,&observed)==-22,"invalid pair atomic");check(0,7,256);
 next=(struct limit){257,257};require(limits(0,&next,0)==-1,"real ceiling");check(0,7,256);
 require(limits(999999,(void*)1,0)==-14&&limits(999999,0,0)==-3,"copyin before missing target");
 require(limits(0,(void*)1,0)==-14,"bad input does not mutate");check(0,7,256);
 next=(struct limit){5,64};require(limits(0,&next,&next)==0&&next.soft==7&&next.hard==256,"overlapping old/new snapshot");check(0,5,64);
 set(6,256);out("NOFILE input validation/copyout side effect/root ceiling OK\n");
 require(call(59,(long)pair,0,0,0)==0,"control pipe");
 long child=fork();if(!child){check(0,6,256);call(57,pair[1],0,0,0);set(3,64);
  require(open("/sample.bin",0)==-24,"child limit enforced");char token=0;require(call(63,pair[0],(long)&token,1,0)==1&&token=='X',"existing control fd");
  check(0,5,64);end(7);
 }
 check(0,6,256);check(child,3,64);
 next=(struct limit){5,64};require(limits(child,&next,&observed)==0&&observed.soft==3&&observed.hard==64,"modify waiting child");
 require(call(64,pair[1],(long)"X",1,0)==1,"release child");call(124,0,0,0,0);check(child,5,64); // Limit persists after child Files/VM teardown.
 waitfor(child,7<<8);require(limits(child,0,0)==-3,"reaped PID gone");check(0,6,256);
 call(57,pair[0],0,0,0);call(57,pair[1],0,0,0);call(57,200,0,0,0);
 require(call(35,-100,(long)"/tmp/nofile-data",0,0)==0,"cleanup file");
 set(256,256);out("NOFILE fork/peer update/zombie ownership/reclamation OK\n");out("NOFILE PROBE COMPLETE\n");end(0);
}
