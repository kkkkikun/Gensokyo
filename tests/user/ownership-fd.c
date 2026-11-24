/* Original raw RV64 ABI probe: real owner metadata and descriptor state. */
typedef unsigned long word;
static long call(long n,long x0,long x1,long x2,long x3,long x4){
    register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;
    register long a2 asm("a2")=x2;register long a3 asm("a3")=x3;
    register long a4 asm("a4")=x4;register long a5 asm("a5")=0;
    register long a7 asm("a7")=n;
    asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("OWNER FAIL ");out(s);out("\n");end(99);}}
static long ctl(long fd,long cmd,long arg){return call(25,fd,cmd,arg,0,0);}
static unsigned int st[32];
static void owner(long fd,unsigned int uid,unsigned int gid){require(call(80,fd,(long)st,0,0,0)==0 && st[6]==uid && st[7]==gid,"actual fstat owner");}
static char block[4096];
__attribute__((noreturn))void _start(void){
    for(long n=174;n<=177;++n)require(call(n,0,0,0,0,0)==0,"immutable root credentials");
    require(call(34,-100,(long)"/tmp/ownership",0755,0,0)==0,"mkdir");
    long dir=call(56,-100,(long)"/tmp/ownership",0x10000,0,0);
    long fd=call(56,dir,(long)"file",0xc2,06751,0);
    require(dir==3 && fd==4,"open relative file");owner(fd,0,0);
    require(call(54,dir,(long)"file",42,43,0x100)==0,"fchownat relative fifth argument");owner(fd,42,43);
    require((st[4]&07777)==0751,"chown strips executable setid");
    require(call(54,fd,(long)"",-1,55,0x1000)==0,"empty-path owner update");owner(fd,42,55);
    require(call(54,fd,(long)"",0,0,0)==-2 && call(54,dir,(long)"file",0,0,1)==-22,"empty/flags rejected");
    require(call(54,dir,1,0,0,0)==-14 && call(54,999,(long)"",0,0,0x1000)==-9,"pointer/descriptor failures");owner(fd,42,55);
    require(call(55,fd,66,-1,0,0)==0,"fchown open node");owner(fd,66,55);
    require(call(53,dir,(long)"file",0640,0,0)==0,"fchmodat relative");owner(fd,66,55);
    require((st[4]&07777)==0640,"chmod updates permission bits only");
    require(call(52,fd,0750,0,0,0)==0,"fchmod open handle");owner(fd,66,55);
    require((st[4]&07777)==0750,"fchmod leaves ownership");
    require(call(53,dir,1,0777,0,0)==-14 && call(53,-100,(long)"/sample.bin",0777,0,0)==-30,"chmod bad pointer/readonly");
    require(call(54,-100,(long)"/sample.bin",-1,-1,0)==-30 && call(54,-100,(long)"/proc/meminfo",0,0,0)==-30,"readonly lower/proc");
    require(ctl(fd,1,0)==0 && ctl(fd,1030,10)==10 && ctl(10,1,0)==1,"duplicate minimum/cloexec");
    require(ctl(fd,2,1)==0 && ctl(fd,2,0)==0 && ctl(10,1,0)==1,"fd-local flags");
    require(ctl(fd,0,10)==11 && ctl(11,1,0)==0 && ctl(fd,0,128)==-22 && ctl(999,3,0)==-9,"duplicate bound/bad fd");
    require(call(64,fd,(long)"first",5,0,0)==5 && call(62,fd,0,0,0,0)==0,"offset setup");
    require(ctl(10,4,0xc01)==0 && (ctl(fd,3,0)&0xc03)==0xc02,"shared flags retain access mode");
    require(call(64,fd,(long)"!",1,0,0)==1 && call(62,10,0,1,0,0)==6,"shared append offset");
    require(ctl(fd,4,0x4000)==-95 && (ctl(fd,3,0)&0xc03)==0xc02,"unsupported flags retain state");
    long child=call(220,17,0,0,0,0);require(child>=0,"fork");
    if(child==0){require(ctl(10,4,0x400)==0 && ctl(fd,2,1)==0,"child shared status/local FD flags");end(7);}
    int status=0;require(call(260,child,(long)&status,0,0,0)==child && status==(7<<8),"wait");
    require((ctl(fd,3,0)&0xc00)==0x400 && ctl(fd,1,0)==0,"parent shared status/local cloexec");
    call(57,10,0,0,0,0);call(57,11,0,0,0,0);
    require(call(35,dir,(long)"file",0,0,0)==0 && call(54,fd,(long)"",-1,77,0x1000)==0,"unlinked owner update");owner(fd,66,77);
    long newer=call(56,dir,(long)"file",0xc2,02600,0);require(newer==5,"recreated file");owner(newer,0,0);
    require(call(55,newer,1,2,0,0)==0,"non-executable ownership");owner(newer,1,2);
    require((st[4]&02000)!=0,"non-executable SGID preserved");
    call(57,fd,0,0,0,0);call(57,newer,0,0,0,0);
    require(call(35,dir,(long)"file",0,0,0)==0 && call(57,dir,0,0,0,0)==0 && call(35,-100,(long)"/tmp/ownership",0x200,0,0)==0,"cleanup");
    out("OWNER identity/metadata/fchownat/readonly/fork/fcntl OK\n");
    int p[2];require(call(59,(long)p,0,0,0,0)==0,"pipe");
    require(ctl(p[0],4,0x800)==0 && call(63,p[0],(long)block,1,0,0)==-11,"fcntl read nonblock");
    require(ctl(p[1],4,0x800)==0 && call(64,p[1],(long)block,4096,0,0)==4096 && call(64,p[1],(long)block,1,0,0)==-11,"fcntl write nonblock");
    call(57,p[0],0,0,0,0);call(57,p[1],0,0,0,0);
    out("OWNER pipe status flags and reclamation OK\nOWNER PROBE COMPLETE\n");end(0);
}
