/* Original RV64 syscall integration probe: canonical file sharing, not copied aliases. */
static long call(long n,long x0,long x1,long x2,long x3,long x4,long x5){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;
 register long a3 asm("a3")=x3;register long a4 asm("a4")=x4;register long a5 asm("a5")=x5;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0,0,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("SHARED FAIL ");out(s);out("\n");end(99);}}
static long map(long length,long prot,long flags,long fd,long off){return call(222,0,length,prot,flags,fd,off);}
static void unmap(long p,long n){require(call(215,p,n,0,0,0,0)==0,"munmap");}
static long fork(void){long p=call(220,17,0,0,0,0,0);require(p>=0,"fork");return p;}
static void waitfor(long p,int code){int s=0;require(call(260,p,(long)&s,0,0,0,0)==p&&s==code,"wait status");}
__attribute__((noreturn))void _start(void){
 const char*name="/tmp/shared-file";long f=call(56,-100,(long)name,0xc2,0600,0,0);require(f==3,"create");
 require(call(46,f,4100,0,0,0,0)==0,"size");
 long x=map(12288,3,1,f,0);require(x>0,"shared file map");volatile char*a=(void*)x;
 long y=map(4096,3,1,f,4096);require(y>0,"second file-offset alias");volatile char*b=(void*)y;
 long z=map(8192,3,2,f,0);require(z>0,"private control");volatile char*c=(void*)z;
 a[4096]='P';require(b[0]=='P'&&c[4096]==0,"shared aliases/private isolation");
 require(call(62,f,0,1,0,0,0)==0,"mmap leaves offset");
 char byte=0;require(call(62,f,4096,0,0,0,0)==4096&&call(63,f,(long)&byte,1,0,0,0)==1&&byte=='P',"mapping to fd read");
 require(call(62,f,4097,0,0,0,0)==4097&&call(64,f,(long)"D",1,0,0,0)==1&&a[4097]=='D'&&b[1]=='D',"fd write to aliases");
 require(call(62,f,4100,0,0,0,0)==4100,"end seek");
 require(call(46,f,0,0,0,0,0)==-16&&call(64,f,(long)"X",1,0,0,0)==-16,"EOF mutations refused atomically");
 long ro=call(56,-100,(long)name,0,0,0,0);require(ro==4,"readonly fd");
 require(map(4096,3,1,ro,0)==-13,"readonly shared writable denied");
 long r=map(4096,1,1,ro,0);require(r>0&&call(226,r,4096,3,0,0,0)==-13,"mprotect cannot gain fd write");
 long child=fork();if(!child){require(a[4096]=='P'&&b[1]=='D',"inherited bytes");a[4096]='C';c[4096]='I';unmap(y,4096);end(7);}waitfor(child,7<<8);
 require(a[4096]=='C'&&b[0]=='C'&&c[4096]==0,"child shared store/private copy");
 require(call(226,y,4096,0,0,0,0)==0&&call(226,y,4096,3,0,0,0)==0&&b[0]=='C',"PROT_NONE retains canonical page");
 child=fork();if(!child){byte=a[8192];end(byte);}waitfor(child,7);
 require(call(35,-100,(long)name,0,0,0,0)==0,"unlink mapped inode");
 call(57,f,0,0,0,0,0);call(57,ro,0,0,0,0,0);
 f=call(56,-100,(long)name,0xc2,0600,0,0);require(f==3,"recreate");
 require(call(46,f,4096,0,0,0,0)==0,"new inode resize");long fresh=map(4096,3,1,f,0);require(fresh>0&&*(volatile char*)fresh==0,"distinct recreated backing");
 a[0]='U';require(*(volatile char*)r=='U',"close/unlink retains mappings");
 unmap(x+4096,4096);require(b[0]=='C',"partial unmap independent alias");
 unmap(x,4096);unmap(x+8192,4096);unmap(y,4096);unmap(z,8192);unmap(r,4096);unmap(fresh,4096);
 require(call(46,f,0,0,0,0,0)==0,"last unmap releases EOF guard");call(57,f,0,0,0,0,0);call(35,-100,(long)name,0,0,0,0);
 out("SHARED canonical aliases/fd IO/fork/private/EOF/permissions/lifecycle OK\n");out("SHARED PROBE COMPLETE\n");end(0);
}
