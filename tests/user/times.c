/* Original RV64 CPU accounting probe. Uses raw Linux ABI, never libc time. */
static long call(long n,long x0,long x1,long x2,long x3){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;register long a3 asm("a3")=x3;
 register long a4 asm("a4")=0;register long a5 asm("a5")=0;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("TIMES FAIL ");out(s);out("\n");end(99);}}
struct tms{long u,s,cu,cs;};struct ts{long sec,nsec;};
static long snapshot(struct tms*t){long v=call(153,(long)t,0,0,0);require(v>=0,"times");return v;}
static unsigned long number(const char*s){unsigned long n=0;while(*s)n=n*10+*s++-'0';return n;}
#ifdef TARGET
void start(unsigned long*sp){char**a=(void*)(sp+1);require(sp[0]==6,"exec argc");struct tms t;snapshot(&t);
 require((unsigned long)call(172,0,0,0,0)==number(a[1]),"exec same PID");
 require(t.u>=(long)number(a[2])&&t.s>=(long)number(a[3])&&t.cu>=(long)number(a[4])&&t.cs>=(long)number(a[5]),"exec preserves own and waited counters");
 out("TIMES exec cumulative accounting OK\nTIMES PROBE COMPLETE\n");end(0);
}
#else
static unsigned long ns(void){struct ts t;require(call(113,1,(long)&t,0,0)==0,"monotonic clock");return t.sec*1000000000UL+t.nsec;}
static void busy(unsigned long ms){unsigned long until=ns()+ms*1000000;volatile unsigned long v=1;do{for(int i=0;i<20000;i++)v=v*1664525+1013904223;}while(ns()<until);}
static long fork(void){long p=call(220,17,0,0,0);require(p>=0,"fork");return p;}
static void waitfor(long p){int s;require(call(260,p,(long)&s,0,0)==p&&s==0,"wait child");}
static void decimal(char*s,unsigned long n){char b[24];int i=0;do{b[i++]=n%10+'0';n/=10;}while(n);int j=0;while(i)s[j++]=b[--i];s[j]=0;}
void start(unsigned long*sp){(void)sp;struct tms a,b,c;long wall=snapshot(&a);busy(160);snapshot(&b);
 require(b.u>=a.u+8&&b.cu==0&&b.cs==0,"actual user CPU growth");
 struct ts duration={0,180000000};
 unsigned long sleep_start=ns();
 require(call(101,(long)&duration,0,0,0)==0,"scheduled nanosleep");
 unsigned long slept=ns()-sleep_start;
 snapshot(&c);
 require(slept>=180000000UL,"nanosleep elapsed wall time");
 require(c.s>=b.s&&c.s-b.s<=4&&c.u>=b.u&&c.u-b.u<=4,
         "suspended nanosleep excludes blocked time from CPU accounting");
 require(call(153,0,0,0,0)>=wall&&call(153,1,0,0,0)==-14,"NULL and bad address");
 long memory=call(222,0,8192,3,0x22);require(memory>0,"map output boundary");unsigned char*tail=(void*)(memory+4096-16);for(int i=0;i<16;i++)tail[i]=0x5a;
 require(call(226,memory+4096,4096,0,0)==0,"protect next page");require(call(153,(long)tail,0,0,0)==-14,"whole output check");for(int i=0;i<16;i++)require(tail[i]==0x5a,"no partial tms output");require(call(215,memory,8192,0,0)==0,"unmap");
 out("TIMES user/kernel partition and ABI errors OK\n");
 int p[2];require(call(59,(long)p,0,0,0)==0,"pipe");snapshot(&a);wall=call(153,0,0,0,0);long child=fork();
 if(!child){call(57,p[0],0,0,0);struct tms initial;snapshot(&initial);require(initial.u<=2&&initial.s<=2&&initial.cu==0&&initial.cs==0,"fork counters start zero");busy(300);snapshot(&initial);require(call(64,p[1],(long)&initial,32,0)==32,"send usage");end(0);}
 call(57,p[1],0,0,0);struct tms child_usage;require(call(63,p[0],(long)&child_usage,32,0)==32,"read child usage");char eof;require(call(63,p[0],(long)&eof,1,0)==0,"zombie before wait");call(57,p[0],0,0,0);
 long elapsed=call(153,0,0,0,0)-wall;snapshot(&b);require(elapsed>=18&&b.u-a.u<8&&b.s-a.s<10,"blocked task excludes other CPU");
 require(b.cu==0&&b.cs==0&&child_usage.u>=15,"zombie not accumulated before wait");
 require(call(260,child,1,0,0)==-14,"wait copyout EFAULT consumes child");snapshot(&c);require(c.cu>=child_usage.u&&c.cu<child_usage.u+5,"wait transfers actual child CPU");
 require(call(260,child,0,0,0)==-10,"cannot double reap");snapshot(&b);require(b.cu==c.cu&&b.cs==c.cs,"no double credit");
 out("TIMES fork/blocked/zombie/wait-EFAULT ownership OK\n");
 require(call(59,(long)p,0,0,0)==0,"nested pipe");long nested=fork();
 if(!nested){call(57,p[0],0,0,0);long grand=fork();if(!grand){busy(140);end(0);}waitfor(grand);busy(140);struct tms t;snapshot(&t);require(t.cu>=7,"child waited descendant");require(call(64,p[1],(long)&t,32,0)==32,"nested usage");end(0);}
 call(57,p[1],0,0,0);struct tms nested_usage;require(call(63,p[0],(long)&nested_usage,32,0)==32,"nested read");call(57,p[0],0,0,0);waitfor(nested);snapshot(&a);require(a.cu>=c.cu+nested_usage.u+nested_usage.cu-1,"include waited descendants");
 out("TIMES waited descendants accumulate once OK\n");
 static char args[5][24];decimal(args[0],call(172,0,0,0,0));decimal(args[1],a.u);decimal(args[2],a.s);decimal(args[3],a.cu);decimal(args[4],a.cs);
 char*argv[]={"times-target",args[0],args[1],args[2],args[3],args[4],0};call(221,(long)"/times_target",(long)argv,0,0);require(0,"exec returned");
}
#endif
asm(".global _start\n_start:\n mv a0, sp\n tail start\n");
