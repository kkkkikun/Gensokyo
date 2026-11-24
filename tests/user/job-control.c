/* Original RV64 process-group/session probe, with real group waits and kills. */
static long call(long n,long x0,long x1,long x2,long x3){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;
 register long a3 asm("a3")=x3;register long a4 asm("a4")=0;register long a5 asm("a5")=0;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("JOB FAIL ");out(s);out("\n");end(99);}}
static long fork(void){long p=call(220,17,0,0,0);require(p>=0,"fork");return p;}
__attribute__((noreturn))static void spin(void){for(;;)call(124,0,0,0,0);}
static long pg(long p){return call(155,p,0,0,0);}static long sid(long p){return call(156,p,0,0,0);}
static long setpg(long p,long g){return call(154,p,g,0,0);}static long kill(long p,long s){return call(129,p,s,0,0);}
static int status;
static void waitfor(long p,int code){require(call(260,p,(long)&status,0,0)==p&&status==code,"wait");}
__attribute__((noreturn))void _start(void){
 long own=call(172,0,0,0,0),supervisor=call(173,0,0,0,0);
 require(supervisor>0&&supervisor!=own&&pg(0)==supervisor&&sid(0)==supervisor,"owned bootstrap session");
 long meta=call(56,-100,(long)"/proc/sys/kernel/pid_max",0,0);require(meta==3,"open actual PID ceiling");
 char limit[16]={0};long size=call(63,meta,(long)limit,16,0),ceiling=0;require(size>1&&size<16&&limit[size-1]=='\n',"PID ceiling format");
 for(long i=0;i<size-1;++i){require(limit[i]>='0'&&limit[i]<='9',"PID decimal");ceiling=ceiling*10+limit[i]-'0';}
 require(ceiling>own&&call(63,meta,(long)limit,16,0)==0,"PID bound/EOF");call(57,meta,0,0,0);
 require(call(56,-100,(long)"/proc/sys/kernel/pid_max",1,0)==-30,"PID policy is read-only");
 require(pg(supervisor)==supervisor&&sid(supervisor)==supervisor&&kill(supervisor,0)==0,"supervisor exists");
 require(kill(supervisor,9)==-1&&setpg(supervisor,0)==-3,"supervisor cannot be stopped/reparented");
 require(setpg(0,0)==0&&pg(0)==own&&sid(0)==supervisor,"create real process group");
 require(pg(0x100000000L)==own,"pid_t width");
 require(setpg(0,-1)==-22&&setpg(-1,0)==-3&&setpg(0,9999)==-1&&pg(0)==own,"failed changes atomic");
 require(call(157,0,0,0,0)==-1,"group leader cannot setsid");
 long a=fork();if(!a)spin();require(pg(a)==own&&sid(a)==supervisor,"fork membership");
 require(setpg(a,0)==0&&pg(a)==a&&call(260,0,0,1,0)==-10,"parent group selection excludes child");
 long b=fork();if(!b)spin();require(setpg(b,a)==0&&pg(b)==a,"join existing group");
 require(kill(-a,0)==0&&kill(-9999,0)==-3&&kill(-a,65)==-22,"group existence/range");
 require(kill(-a,10)==-95&&kill(a,0)==0&&kill(b,0)==0,"unsupported normal signal leaves peers alive");
 require(kill(-a,9)==0,"kill real group");
 long first=call(260,-a,(long)&status,0,0);require((first==a||first==b)&&status==9,"negative group wait");
 long remaining=first==a?b:a;require(pg(first)==-3&&pg(remaining)==a,"group survives leader reap");
 require(call(260,-a,(long)&status,0,0)==remaining&&status==9&&kill(-a,0)==-3,"last group member reclaimed");
 require(call(260,0,0,1,0)==-10,"empty group wait");
 out("JOB groups/fork/permissions/group-wait/SIGKILL OK\n");
 long c=fork();if(!c){long me=call(172,0,0,0,0);require(call(157,0,0,0,0)==me&&sid(0)==me&&pg(0)==me,"setsid identity");require(setpg(0,0)==-1,"session leader EPERM");spin();}
 require(sid(c)==c&&pg(c)==c&&setpg(c,own)==-1,"cross-session change forbidden");
 require(kill(c,9)==0,"stop isolated session");waitfor(c,9);
 out("JOB sessions and immutable supervisor OK\n");
 int fds[2];require(call(59,(long)fds,0,0,0)==0,"pipe");
 long d=fork();if(!d){
   long g=fork();if(!g)spin();int wire=(int)g;
   require(call(64,fds[1],(long)&wire,4,0)==4,"announce grandchild");
   require(call(260,0,(long)&status,0,0)==g&&status==9,"wait group captured before parent changed it");end(7);
 }
 int wire=0;require(call(63,fds[0],(long)&wire,4,0)==4&&wire>0,"receive grandchild");
 call(124,0,0,0,0);require(setpg(d,0)==0&&pg(d)==d&&pg(wire)==own,"change blocked caller group");
 require(kill(wire,9)==0,"stop awaited grandchild");waitfor(d,7<<8);
 call(57,fds[0],0,0,0);call(57,fds[1],0,0,0);
 long e=fork();if(!e){require(kill(0,0)==0,"own group probe");require(kill(call(172,0,0,0,0),9)==0,"self kill must not return");end(99);}waitfor(e,9);
 out("JOB wait snapshot/blocked cleanup/self-kill OK\n");
 require(call(59,(long)fds,0,0,0)==0,"blocked reader pipe");
 long f=fork();if(!f){call(57,fds[1],0,0,0);char in;call(63,fds[0],(long)&in,1,0);end(99);}
 call(57,fds[0],0,0,0);require(kill(f,9)==0,"kill suspended reader");waitfor(f,9);
 unsigned long ignored[3]={1,0,0},normal[3]={0,0,0};
 require(call(134,13,(long)ignored,0,8)==0,"ignore pipe signal");
 require(call(64,fds[1],(long)"X",1,0)==-32,"killed reader released last endpoint");
 require(call(134,13,(long)normal,0,8)==0,"restore pipe disposition");call(57,fds[1],0,0,0);
 out("JOB killed blocked pipe releases endpoint OK\n");out("JOB PROBE COMPLETE\n");end(0);
}
