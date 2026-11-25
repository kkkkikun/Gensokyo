/* Original VM lifecycle probe, not an upstream score. */
typedef unsigned long word;
static long call(long n,long x0,long x1,long x2,long x3,long x4,long x5){
    register long a0 __asm__("a0")=x0,a1 __asm__("a1")=x1,a2 __asm__("a2")=x2,a3 __asm__("a3")=x3;
    register long a4 __asm__("a4")=x4,a5 __asm__("a5")=x5,a7 __asm__("a7")=n;
    __asm__ volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char *p){long n=0;while(p[n])++n;call(64,1,(long)p,n,0,0,0);}
__attribute__((noreturn)) static void end(long n){call(94,n,0,0,0,0,0);for(;;){}}
static void require(int good,const char *p){if(!good){out(p);end(99);}}
static long map(long address,long length,long prot,long flags,long fd,long offset){return call(222,address,length,prot,flags,fd,offset);}
static long protect(long address,long length,long prot){return call(226,address,length,prot,0,0,0);}
static long unmap(long address,long length){return call(215,address,length,0,0,0,0);}
static void wait_for(long child,int expected){int status=-1;require(child>0 && call(260,child,(long)&status,0,0,0,0)==child && status==expected,"VM FAIL wait status\n");}
static void fault(volatile unsigned char *p,int write,int signal){
    long child=call(220,17,0,0,0,0,0);require(child>=0,"VM FAIL fork fault\n");
    if(child==0){if(write)*p=99;else{volatile unsigned char byte=*p;(void)byte;}end(99);}
    wait_for(child,signal);
}
__attribute__((noreturn)) void _start(void){
    require(unmap(0,4096)==0 && protect(0,4096,1)==-12,"VM FAIL empty zero-page range semantics\n");
    require(map(0,0,3,0x22,-1,0)==-22,"VM FAIL zero length\n");
    require(map(0,4096,8,0x22,-1,0)==-22,"VM FAIL invalid prot\n");
    require(map(0,4096,3,0x22,-1,1)==-22,"VM FAIL offset alignment\n");
    require(map(0,4096,3,0x23,-1,0)==-95,"VM FAIL unsupported shared validate\n");
    long shared_anon=map(0,4096,3,0x21,-1,0);
    require(shared_anon>0 && *(volatile unsigned char *)shared_anon==0 && unmap(shared_anon,4096)==0,"VM FAIL shared anonymous roundtrip\n");
    long address=map(0,3*4096,3,0x22,-1,0);
    require(address>0 && address%4096==0,"VM FAIL anonymous allocation\n");
    volatile unsigned char *p=(void *)address;
    for(int i=0;i<3*4096;++i)require(p[i]==0,"VM FAIL stale bytes\n");
    p[0]=41;p[4096]=42;p[8192]=43;
    require(protect(address+4096,4096,0)==0,"VM FAIL PROT_NONE\n");
    fault(p+4096,0,11);
    require(map(address+4096,4096,3,0x100022,-1,0)==-17,"VM FAIL reserved no-access collision\n");
    require(protect(address+4096,4096,1)==0 && p[4096]==42,"VM FAIL restore retained bytes\n");
    fault(p+4096,1,11);
    require(protect(address+4096,4096,3)==0,"VM FAIL restore write\n");
    require(unmap(address+4096,4096)==0,"VM FAIL partial unmap\n");
    fault(p+4096,0,11);
    require(protect(address,3*4096,1)==-12,"VM FAIL hole protection must refuse\n");
    p[0]=71;require(p[0]==71,"VM FAIL refused protection changed prefix\n");
    require(map(address+4096,4096,3,0x100022,-1,0)==address+4096 && p[4096]==0,"VM FAIL hole reuse\n");
    require(map(address,4096,3,0x32,-1,0)==address && p[0]==0 && p[8192]==43,"VM FAIL fixed replacement\n");
    p[0]=71;
    require(map(0x10000000,4096,3,0x32,-1,0)==-1,"VM FAIL kernel window replacement\n");
    long child=call(220,17,0,0,0,0,0);require(child>=0,"VM FAIL private fork\n");
    if(child==0){require(p[0]==71,"VM FAIL inherited bytes\n");p[0]=99;require(unmap(address+4096,4096)==0,"VM FAIL child unmap\n");end(7);}
    wait_for(child,7<<8);require(p[0]==71 && p[4096]==0,"VM FAIL child changed parent\n");
    out("VM anonymous, no-access, protection faults, holes, fixed and fork isolation OK\n");
    require(unmap(address,3*4096)==0 && unmap(address,3*4096)==0,"VM FAIL unmap holes\n");

    long fd=call(56,-100,(long)"/vmdata",0,0,0,0);
    require(fd>0,"VM FAIL open backing\n");
    long file=map(0,8192,3,2,fd,0);require(file>0,"VM FAIL private file mapping\n");
    volatile unsigned char *f=(void *)file;
    require(f[0]=='a' && f[25]=='z' && f[26]==0 && f[4095]==0,"VM FAIL file bytes/tail\n");
    require(call(62,fd,0,1,0,0,0)==0,"VM FAIL mapping advanced fd offset\n");
    f[0]='q';unsigned char original=0;
    require(call(63,fd,(long)&original,1,0,0,0)==1 && original=='a',"VM FAIL private write reached file\n");
    require(call(57,fd,0,0,0,0,0)==0 && f[0]=='q',"VM FAIL close invalidated mapping\n");
    fault(f+4096,0,7);
    require(protect(file+4096,4096,0)==0,"VM FAIL protect EOF none\n");fault(f+4096,0,11);
    require(protect(file+4096,4096,1)==0,"VM FAIL protect EOF restore\n");fault(f+4096,0,7);
    require(unmap(file,8192)==0,"VM FAIL file unmap\n");
    out("VM real file copy, zero tail, unchanged offset, private write, close and EOF signals OK\n");

    long code=map(0,4096,3,0x22,-1,0);require(code>0,"VM FAIL code allocation\n");
    volatile unsigned int *words=(void *)code;words[0]=0x00700513;words[1]=0x00008067;
    require(protect(code,4096,5)==0,"VM FAIL code RX\n");
    long (*function)(void)=(void *)code;require(function()==7,"VM FAIL execute after instruction fence\n");
    fault((void *)code,1,11);
    require(unmap(code,4096)==0,"VM FAIL code unmap\n");
    long none=map(0,4096,0,0x22,-1,0);require(none>0,"VM FAIL no-access allocation\n");
    long hint=map(none,4096,3,0x22,-1,0);require(hint>0 && hint!=none,"VM FAIL hint overwrote reservation\n");
    require(protect(none,4096,3)==0 && *(volatile word *)none==0,"VM FAIL no-access activation\n");
    require(unmap(none,4096)==0 && unmap(hint,4096)==0,"VM FAIL reservation cleanup\n");
    out("VM executable transition, kernel isolation and reservation cleanup OK\n");
    out("VM PROBE COMPLETE\n");end(0);
}
