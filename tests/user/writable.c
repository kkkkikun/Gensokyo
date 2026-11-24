/* Original raw-ABI writable mount probe. Not LTP or a scored basic test. */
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
static void out(const char *s) {long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn)) static void end(long n) {call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char *s) {if(!ok){out("WRITABLE FAIL ");out(s);out("\n");end(99);}}
static long open(const char *s,long flags) {return call(56,-100,(long)s,flags,0666);}
static int same(const char *a,const char *b,int n) {for(int i=0;i<n;++i)if(a[i]!=b[i])return 0;return 1;}
struct iov {word base,len;};
__attribute__((noreturn)) void _start(void) {
    char b[32]; unsigned char st[128];
    require(call(166,0077,0,0,0)==0022,"initial umask");
    require(call(34,-100,(long)"/tmp/dir/",0777,0)==0,"mkdir trailing slash");
    long d=open("/tmp/dir",0x10000);
    require(d==3,"directory open");
    long fd=call(56,d,(long)"data",0xc2,0666);
    require(fd==4,"relative create/exclusive");
    require(open("/tmp/dir/data",0xc2)==-17,"exclusive existing");
    require(call(80,fd,(long)st,0,0)==0 && (*(unsigned int *)(st+16)&0777)==0600,"mode/umask");
    require(call(64,fd,(long)"abc",3,0)==3,"write bytes");
    require(call(62,fd,0,0,0)==0 && call(63,fd,(long)b,3,0)==3 && same(b,"abc",3),"read back");
    require(call(64,fd,0x80200000,1,0)==-14 && call(62,fd,0,1,0)==3,"fault rollback");
    struct iov v[2]={{(word)"de",2},{0x80200000,1}};
    require(call(66,fd,(long)v,2,0)==2 && call(62,fd,0,1,0)==5,"writev prefix fault");
    v[0].len=(word)-1;
    require(call(66,fd,(long)v,2,0)==-22 && call(62,fd,0,1,0)==5,"iovec validation before write");
    require(call(66,fd,1,0,0)==0,"empty iov");
    require(call(46,fd,2,0,0)==0 && call(46,fd,5,0,0)==0,"truncate/regrow");
    require(call(62,fd,0,0,0)==0 && call(63,fd,(long)b,5,0)==5 && same(b,"ab\0\0\0",5),"truncate zeros");
    require(call(46,fd,-1,0,0)==-22,"negative truncate");
    long append=open("/tmp/dir/data",0x401);
    require(append==5 && call(62,append,0,0,0)==0 && call(64,append,(long)"!",1,0)==1 && call(62,append,0,1,0)==6,"append ignores seek");
    require(call(63,append,(long)b,1,0)==-9,"write-only read");
    long ro=open("/tmp/dir/data",0);
    require(ro==6 && call(64,ro,(long)"x",1,0)==-9 && call(46,ro,0,0,0)==-22,"read-only mutation");
    require(open("/sample.bin",1)==-30 && call(34,-100,(long)"/other",0777,0)==-30,"lower readonly");
    require(open("/tmp/dir/data/../x",0x42)==-20,"type before dotdot");
    require(call(35,-100,(long)"/tmp/dir",0x200,0)==-39,"nonempty rmdir");
    out("WRITABLE bytes/truncate/append/access/umask/error-prefix OK\n");

    long child=call(220,17,0,0,0);
    require(child>=0,"fork");
    if(child==0){require(call(64,append,(long)"C",1,0)==1,"child shared bytes");require(call(166,0022,0,0,0)==0077,"child copied umask");end(7);}
    int status=0;
    require(call(260,child,(long)&status,0,0)==child && status==(7<<8),"wait");
    require(call(62,append,0,1,0)==7 && call(166,0077,0,0,0)==0077,"shared offset/local umask");
    require(call(35,d,(long)"data",0,0)==0,"unlink open");
    require(open("/tmp/dir/data",0)==-2,"removed name");
    require(call(62,fd,0,0,0)==0 && call(63,fd,(long)b,7,0)==7 && same(b,"ab\0\0\0!C",7),"old inode alive");
    require(call(80,fd,(long)st,0,0)==0 && *(unsigned int *)(st+20)==0,"unlinked nlink");
    long newer=open("/tmp/dir/data",0xc2);
    require(newer==7 && call(64,newer,(long)"new",3,0)==3,"recreated inode");
    long ids[128]; int n=0;
    while(n<128){long x=call(23,1,0,0,0);if(x==-24)break;require(x>=0,"fill table");ids[n++]=x;}
    require(open("/tmp/dir/data",0x202)==-24,"EMFILE before truncate");
    require(open("/tmp/must-not-exist",0x42)==-24,"EMFILE before create");
    for(int i=0;i<n;++i)require(call(57,ids[i],0,0,0)==0,"close fill");
    require(call(62,newer,0,2,0)==3 && open("/tmp/must-not-exist",0)==-2,"EMFILE preserved fs");
    require(call(46,newer,128*1024+1,0,0)==-27 && call(62,newer,0,2,0)==3,"size bound rollback");
    long trunc=open("/tmp/dir/data",0x202);
    require(trunc==8 && call(62,newer,0,2,0)==0 && call(57,trunc,0,0,0)==0,"open truncation/current size");
    require(call(64,newer,1,0,0)==0,"zero write ignores buffer");
    for(long x=4;x<=7;++x)require(call(57,x,0,0,0)==0,"close files");
    require(call(35,d,(long)"data",0,0)==0 && call(57,d,0,0,0)==0,"cleanup file/dirfd");
    require(call(35,-100,(long)"/tmp/dir",0x200,0)==0,"cleanup directory");
    require(call(35,-100,(long)"/tmp",0x200,0)==-16,"mount busy");
    require(call(34,-100,(long)"/tmp/old",0777,0)==0,"old directory");
    long stale=open("/tmp/old",0x10000);
    require(stale==3 && call(49,(long)"/tmp/old",0,0,0)==0,"old cwd/dirfd");
    require(call(35,-100,(long)"/tmp/old",0x200,0)==0 && call(34,-100,(long)"/tmp/old",0777,0)==0,"replace old directory");
    require(call(56,stale,(long)"new",0x42,0666)==-2 && open("new",0x42)==-2 && call(17,(long)b,sizeof(b),0,0)==-2,"old handles must not retarget");
    require(open("/tmp/old/new",0)==-2 && call(49,(long)"/",0,0,0)==0 && call(57,stale,0,0,0)==0,"escape detached cwd");
    require(call(35,-100,(long)"/tmp/old",0x200,0)==0,"cleanup replacement");
    out("WRITABLE fork/open-unlink/recreate/fd-capacity/reclaim OK\n");
    out("WRITABLE PROBE COMPLETE\n");
    end(0);
}
