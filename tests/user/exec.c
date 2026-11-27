/* Original RV64 exec transaction probe. One source builds caller and target. */
static long call(long n,long x0,long x1,long x2,long x3){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;register long a3 asm("a3")=x3;
 register long a4 asm("a4")=0;register long a5 asm("a5")=0;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("EXEC FAIL ");out(s);out("\n");end(99);}}
static int eq(const char*a,const char*b){while(*a&&*a==*b){++a;++b;}return *a==*b;}
static unsigned long number(const char*s){unsigned long n=0;while(*s)n=n*10+*s++-'0';return n;}
struct action{unsigned long handler,flags,mask;};
struct limit{unsigned long soft,hard;};
static void state(void){struct limit n;require(call(261,0,7,0,(long)&n)==0&&n.soft==8&&n.hard==64,"limit preserved");
 struct action a;require(call(134,10,0,(long)&a,8)==0&&a.handler==0,"caught reset");
 require(call(134,12,0,(long)&a,8)==0&&a.handler==1,"ignore preserved");unsigned long mask;
 require(call(135,2,0,(long)&mask,8)==0&&mask==4096,"mask preserved");
 unsigned long head,len;require(call(100,0,(long)&head,(long)&len,0)==0&&head==0&&len==24,"robust registration reset");
 require(call(25,101,1,0,0)==-9&&call(25,100,1,0,0)==0,"CLOEXEC vs retained high FD");
 char b[2];require(call(63,100,(long)b,1,0)==1&&b[0]=='b',"shared retained offset");
}
#ifdef TARGET
void start(unsigned long *sp){
 unsigned long argc=sp[0];char**argv=(void*)(sp+1);char**env=argv+argc+1;
 require(((unsigned long)sp&15)==0&&argc==9&&argv[argc]==0,"aligned argc argv terminator");
 require(eq(argv[0],"/exec_target")&&eq(argv[1],"outer words")&&eq(argv[2],"/exec_middle")&&eq(argv[3],"inner words"),"nested script argv prefix");
 argv+=4;
 require(eq(argv[0],"./exec_script")&&eq(argv[1],"")&&number(argv[2])==(unsigned long)call(172,0,0,0,0),"argv and same pid");
 require(number(argv[3])==(unsigned long)call(155,0,0,0,0)&&number(argv[4])==(unsigned long)call(156,0,0,0,0),"group session retained");
 require(eq(env[0],"K=exec")&&env[1][0]==0&&env[2][4999]=='q'&&env[2][5000]==0&&env[3]==0,"env across stack pages");
 unsigned long*aux=(void*)(env+4);int execfn=0,random=0;
 for(;aux[0];aux+=2){if(aux[0]==31)execfn=eq((char*)aux[1],"./exec_script");if(aux[0]==25)random=aux[1]!=0;}
 require(execfn&&random,"aux execfn and random");
 unsigned long f;asm volatile("fmv.x.d %0, f31":"=r"(f));require(f==0,"FP reset");state();
 require(call(283,8,0,0,0)==-1,"exec resets membarrier registration");
 out("EXEC replacement argv/env/aux/identity/FD/signals OK\nEXEC USER PAYLOAD END\n");
 require(call(64,4,(long)"x",1,0)==1,"child notify");char b;require(call(63,5,(long)&b,1,0)==1,"child gate");end(23);
}
#else
static char ids[3][24],big[5001],over[16385];static unsigned long pointers[130];
static void decimal(char*s,unsigned long n){char r[24];int i=0;do{r[i++]=n%10+'0';n/=10;}while(n);int j=0;while(i)s[j++]=r[--i];s[j]=0;}
void start(unsigned long *sp){(void)sp;
 require(call(283,16,0,0,0)==0,"register membarrier before exec");
 long fd=call(56,-100,(long)"/sample.bin",0,0);require(fd==3,"open sample");require(call(24,fd,100,0,0)==100&&call(24,fd,101,0x80000,0)==101,"retain/cloexec setup");call(57,fd,0,0,0);
 char b;require(call(63,100,(long)&b,1,0)==1&&b=='a',"offset setup");
 struct action a={0x1234,0,0};require(call(134,10,(long)&a,0,8)==0,"caught setup");a.handler=1;require(call(134,12,(long)&a,0,8)==0,"ignore setup");
 unsigned long mask=4096;require(call(135,2,(long)&mask,0,8)==0,"mask setup");unsigned long robust[3]={0,0,0};require(call(99,(long)robust,24,0,0)==0,"robust setup");
 char*av[]={"a",0};char*ev[]={0};
 for(int i=0;i<8;i++) {
 require(call(221,(long)"/missing",(long)av,(long)ev,0)==-2,"missing image");
 require(call(221,(long)"/bad-elf",(long)av,(long)ev,0)==-8,"invalid ELF rollback");
 require(call(221,(long)"/bad-interp",(long)av,(long)ev,0)==-2,"interpreter failure rollback");
 }
 require(call(221,(long)"/script_missing_interpreter",(long)av,0,0)==-2,"missing script interpreter rollback");
 require(call(221,(long)"/script_loop",(long)av,0,0)==-40,"script recursion bound rollback");
 require(call(221,(long)"/script_malformed",(long)av,0,0)==-8,"malformed script rollback");
 require(call(221,(long)"/sample.bin",(long)av,0,0)==-13,"non-executable permission");
 require(call(221,1,(long)av,0,0)==-14&&call(221,(long)"/exec_target",1,0,0)==-14,"path/vector EFAULT");
 for(int i=0;i<16385;i++)over[i]='x';char*longav[]={over,0};require(call(221,(long)"/exec_target",(long)longav,0,0)==-7,"byte budget E2BIG");
 for(int i=0;i<129;i++)pointers[i]=(unsigned long)"";pointers[129]=0;require(call(221,(long)"/exec_target",(long)pointers,0,0)==-7,"vector bound E2BIG");
 require(call(25,101,1,0,0)==1,"failure preserved CLOEXEC");struct action check;require(call(134,10,0,(long)&check,8)==0&&check.handler==0x1234,"failure preserved signal");
 require(call(283,8,0,0,0)==0,"failed exec preserves membarrier registration");
 out("EXEC preparation errors preserve old image/FD/signals OK\n");
 int p[2],q[2];require(call(59,(long)p,0,0,0)==0&&p[0]==3&&p[1]==4,"notify pipe");require(call(59,(long)q,0,0,0)==0&&q[0]==5&&q[1]==6,"gate pipe");
 struct limit n={8,64};require(call(261,0,7,(long)&n,0)==0,"limit setup");
 long child=call(220,17,0,0,0);require(child>=0,"fork");if(!child){
 require(call(283,8,0,0,0)==0,"fork preserves membarrier registration before exec");
 require(call(99,(long)robust,24,0,0)==0,"child robust setup before exec");
 require(call(96,(long)&robust[2],0,0,0)>0,"child clear_tid setup");
 decimal(ids[0],call(172,0,0,0,0));decimal(ids[1],call(155,0,0,0,0));decimal(ids[2],call(156,0,0,0,0));
 for(int i=0;i<5000;i++)big[i]='q';big[5000]=0;char*args[]={"renamed","",ids[0],ids[1],ids[2],0};char*env[]={"K=exec","",big,0};
 out("EXEC USER PAYLOAD BEGIN\n");
 asm volatile("li t0, 123; fmv.d.x f31,t0":::"t0","f31");
 call(221,(long)"./exec_script",(long)args,(long)env,0);require(0,"exec returned after success");}
 require(call(63,3,(long)&b,1,0)==1,"wait child after exec");require(call(154,child,0,0,0)==-13,"parent setpgid after child exec");
 require(call(25,101,1,0,0)==1,"parent descriptor unchanged");require(call(64,6,(long)"y",1,0)==1,"release child");int status;
 require(call(260,child,(long)&status,2|8,0)==child&&status==(23<<8),"same child PID status with WUNTRACED and WCONTINUED");
 out("EXEC fork/exec parent isolation/setpgid/reap OK\nEXEC PROBE COMPLETE\n");end(0);
}
#endif
asm(".global _start\n_start:\n mv a0, sp\n tail start\n");
