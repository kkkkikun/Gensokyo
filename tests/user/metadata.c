/* Original stat/dirent wire and lifecycle probe; not an official score. */
typedef unsigned long word;
typedef long s64;
typedef unsigned int u32;
struct stat64 {
    word dev, ino; u32 mode, nlink, uid, gid;
    word rdev, pad1; s64 size; u32 blksize, pad2; s64 blocks;
    s64 atime; word ansec; s64 mtime; word mnsec; s64 ctime; word cnsec;
    u32 unused[2];
};
_Static_assert(sizeof(struct stat64)==128,"RV64 stat layout");
static long call(long n,long x0,long x1,long x2,long x3) {
    register long a0 __asm__("a0")=x0,a1 __asm__("a1")=x1,a2 __asm__("a2")=x2,a3 __asm__("a3")=x3;
    register long a4 __asm__("a4")=0,a5 __asm__("a5")=0,a7 __asm__("a7")=n;
    __asm__ volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");
    return a0;
}
static void out(const char *p){long n=0;while(p[n])++n;call(64,1,(long)p,n,0);}
__attribute__((noreturn)) static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char *message){if(!ok){out(message);end(99);}}
static int eq(const char *a,const char *b){while(*a&&*a==*b){++a;++b;}return *a==*b;}
static long open(const char *p,long flags){return call(56,-100,(long)p,flags,0);}
static void dump(const char *label,const void *p,int count){
    static const char hex[]="0123456789abcdef";
    char text[257]; const unsigned char *bytes=p;
    for(int i=0;i<count;++i){text[2*i]=hex[bytes[i]>>4];text[2*i+1]=hex[bytes[i]&15];}
    text[2*count]=0;out(label);out(text);out("\n");
}
static unsigned short le16(const unsigned char *p){return p[0]|(p[1]<<8);}
static word le64(const unsigned char *p){word n=0;for(int i=7;i>=0;--i)n=(n<<8)|p[i];return n;}
static word entry(const unsigned char *bytes,int n,const char *name,int kind,word cookie){
    require(n>=24 && n%8==0 && le16(bytes+16)==n,"META FAIL reclen\n");
    require(le64(bytes)>0 && le64(bytes+8)==cookie && bytes[18]==kind && eq((const char *)bytes+19,name),"META FAIL dirent identity/cookie/type/name\n");
    int end=19;while(end<n&&bytes[end])++end;
    require(end<n,"META FAIL unterminated name\n");
    for(int i=end;i<n;++i)require(bytes[i]==0,"META FAIL dirent padding\n");
    return le64(bytes);
}
__attribute__((noreturn)) void _start(void){
    struct stat64 st,other;
    long fd=open("/metadata.bin",0);
    require(fd>=3 && call(80,fd,(long)&st,0,0)==0,"META FAIL fstat\n");
    require(st.mode==0100640 && st.nlink==3 && st.uid==65537 && st.gid==131074 && st.size==12288 && st.blocks==16 && st.blksize==4096,"META FAIL actual inode fields\n");
    require(st.atime==2147483649L && st.ansec==444444444 && st.mtime==-1 && st.mnsec==0 && st.ctime==2147483647 && st.cnsec==999999999,"META FAIL signed/extra timestamps\n");
    require(st.pad1==0 && st.pad2==0 && st.unused[0]==0 && st.unused[1]==0 && st.rdev==0,"META FAIL stat padding\n");
    dump("META-STAT-HEX ",&st,128);
    require(call(79,999,(long)"/metadata.bin",(long)&other,0)==0,"META FAIL absolute statat\n");
    const unsigned char *x=(void *)&st,*y=(void *)&other;
    for(int i=0;i<128;++i)require(x[i]==y[i],"META FAIL statat differs\n");
    require(call(80,fd,1,0,0)==-14 && call(80,-1,(long)&st,0,0)==-9,"META FAIL stat error\n");
    require(call(80,1,(long)&other,0,0)==0 && (other.mode&0170000)==0020000,"META FAIL console stat\n");
    require(call(62,fd,0,1,0)==0,"META FAIL stat advanced data offset\n");
    out("META real metadata, sparse sectors, signed times, statat and errors OK\n");
    long dir=open("/listing",0x10000);
    require(dir>=3,"META FAIL open directory\n");
    unsigned char bytes[64];
    require(call(61,dir,(long)bytes,1,0)==-22 && call(62,dir,0,1,0)==0,"META FAIL small buffer cursor\n");
    require(call(61,dir,1,24,0)==-14 && call(62,dir,0,1,0)==0,"META FAIL bad buffer cursor\n");
    long n=call(61,dir,(long)bytes,24,0);word ino=entry(bytes,n,".",4,1);
    require(call(80,dir,(long)&other,0,0)==0 && other.ino==ino,"META FAIL directory inode\n");
    long duplicate=call(23,dir,0,0,0);
    n=call(61,duplicate,(long)bytes,24,0);entry(bytes,n,"..",4,2);
    long child=call(220,17,0,0,0);
    require(child>=0,"META FAIL fork\n");
    if(child==0){n=call(61,dir,(long)bytes,32,0);entry(bytes,n,"alpha",8,3);end(7);}
    int status=0;require(call(260,child,(long)&status,0,0)==child && status==(7<<8),"META FAIL child wait\n");
    n=call(61,dir,(long)bytes,32,0);entry(bytes,n,"subdir",4,4);
    require(call(61,dir,1,64,0)==0,"META FAIL EOF should not touch buffer\n");
    long independent=open("/listing",0);
    n=call(61,independent,(long)bytes,24,0);entry(bytes,n,".",4,1);
    long heap=call(214,0,0,0,0);
    require(heap>0 && call(214,heap+4096,0,0,0)==heap+4096,"META FAIL heap for boundary\n");
    unsigned char *tail=(void *)(heap+4096-24);
    require(call(62,dir,0,0,0)==0 && call(61,dir,(long)tail,48,0)==24,"META FAIL partial fault prefix\n");
    entry(tail,24,".",4,1);
    require(call(62,dir,0,1,0)==1,"META FAIL partial fault cursor\n");
    n=call(61,dir,(long)bytes,24,0);entry(bytes,n,"..",4,2);
    require(call(62,dir,0,0,0)==0,"META FAIL rewind\n");
    n=call(61,dir,(long)bytes,sizeof(bytes),0);
    require(n==48 && le64(bytes+8)==1 && le64(bytes+24+8)==2,"META FAIL batch cookies\n");
    require(call(61,fd,(long)bytes,sizeof(bytes),0)==-20,"META FAIL getdents regular\n");
    require(call(57,duplicate,0,0,0)==0 && call(57,independent,0,0,0)==0 && call(57,dir,0,0,0)==0 && call(57,fd,0,0,0)==0,"META FAIL close\n");
    out("META directory wire, shared cookies, fork, rewind and error rollback OK\n");
    out("META PROBE COMPLETE\n");end(0);
}
