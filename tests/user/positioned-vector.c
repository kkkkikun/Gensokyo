/* Original RV64 positioned vector IO probe; derives from our positioned.c. Not an upstream/scored test. */
static long call(long n,long x0,long x1,long x2,long x3){
 register long a0 asm("a0")=x0;register long a1 asm("a1")=x1;register long a2 asm("a2")=x2;register long a3 asm("a3")=x3;
 register long a4 asm("a4")=0x12345678;register long a5 asm("a5")=0;register long a7 asm("a7")=n;
 asm volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long n){call(93,n,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out("VPOSITIONED FAIL ");out(s);out("\n");end(99);}}
static int eq(const char*a,const char*b,int n){for(int i=0;i<n;i++)if(a[i]!=b[i])return 0;return 1;}
static long open(const char*s,long flags){return call(56,-100,(long)s,flags,0600);}
static long pos(long fd){return call(62,fd,0,1,0);}
struct vec {void *base;unsigned long len;};
static long pread(long fd,void*b,long n,long at){struct vec v[3]={{(void*)1,0},{b,n>0?(unsigned long)n/2:0},{n>0?(char*)b+n/2:b,n>0?(unsigned long)n-n/2:(unsigned long)n}};return call(69,fd,(long)v,3,at);}
static long pwrite(long fd,const void*b,long n,long at){struct vec v[3]={{(void*)1,0},{(void*)b,n>0?(unsigned long)n/2:0},{n>0?(char*)b+n/2:(void*)b,n>0?(unsigned long)n-n/2:(unsigned long)n}};return call(70,fd,(long)v,3,at);}
static void checkpos(long fd,long n){require(pos(fd)==n,"shared offset unchanged");}
static char large[6000],readback[6000];
static struct vec empty[1024];
__attribute__((noreturn))void _start(void){
 char b[32]={0};long fd=open("/tmp/vector-data",0xc2);require(fd==3,"create");require(call(64,fd,(long)"abcdef",6,0)==6&&call(62,fd,2,0,0)==2,"initial bytes/seek");
 long duplicate=call(23,fd,0,0,0);require(duplicate==4,"dup");require(pread(fd,b,3,1)==3&&eq(b,"bcd",3),"positioned read content");checkpos(fd,2);checkpos(duplicate,2);
 require(pwrite(duplicate,"XY",2,4)==2,"overwrite at explicit position");checkpos(fd,2);require(pread(fd,b,6,0)==6&&eq(b,"abcdXY",6),"write actual bytes");
 require(pwrite(fd,"!",1,10)==1&&pread(fd,b,11,0)==11&&eq(b,"abcdXY\0\0\0\0!",11),"sparse gap zero");checkpos(duplicate,2);
 long readonly=open("/tmp/vector-data",0);require(pwrite(readonly,"x",1,0)==-9,"read-only pwrite");
 long writeonly=open("/tmp/vector-data",1);require(pread(writeonly,b,1,0)==-9,"write-only pread");
 require(pread(-1,b,1,0)==-9&&pwrite(-1,"x",1,0)==-9,"bad fd");require(pread(-1,b,1,-1)==-22&&pwrite(-1,"x",1,-1)==-22,"negative offset before lookup");
 require(pread(fd,b,1,0x7fffffffffffffffL)==-22&&pwrite(fd,"x",1,0x7fffffffffffffffL)==-22,"signed offset plus count overflow");
 require(pread(fd,(void*)1,0,0x7fffffffffffffffL)==0&&pwrite(fd,(void*)1,0,0x7fffffffffffffffL)==0,"zero count at signed limit");
 require(pread(fd,b,-1,0)==-22&&pwrite(fd,"x",-1,0)==-22,"count exceeds ssize max");
 require(pread(fd,(void*)1,0,0)==0&&pwrite(fd,(void*)1,0,0)==0&&pread(fd,(void*)1,1,100)==0,"zero/EOF no buffer access");checkpos(fd,2);
 require(pread(fd,(void*)1,1,0)==-14&&pwrite(fd,(void*)1,1,0)==-14,"bad buffers");require(pread(fd,b,1,-1)==-22&&pwrite(fd,"x",1,-1)==-22,"negative offset");checkpos(fd,2);
 long dir=open("/tmp",0x10000);require(pread(dir,b,1,0)==-21,"directory pread");call(57,dir,0,0,0);
 int pipe[2];require(call(59,(long)pipe,0,0,0)==0,"pipe");require(pread(pipe[0],b,1,0)==-29&&pwrite(pipe[1],"x",1,0)==-29&&pread(pipe[1],b,0,0)==-29&&pwrite(pipe[0],"x",0,0)==-29,"pipe capability before mode");
 require(call(64,pipe[1],(long)"z",1,0)==1&&pread(pipe[0],b,1,0)==-29&&call(63,pipe[0],(long)b,1,0)==1&&b[0]=='z',"ESPIPE leaves bytes untouched");call(57,pipe[0],0,0,0);call(57,pipe[1],0,0,0);
 long append=open("/tmp/vector-data",0x401);require(append>=0&&call(62,append,1,0,0)==1&&pwrite(append,"A",1,0)==1,"Linux append override");checkpos(append,1);require(pread(fd,b,12,0)==12&&b[0]=='a'&&b[11]=='A',"append wrote at EOF");call(57,append,0,0,0);
 long disk=open("/sample.bin",0);require(pread(disk,b,3,2)==3&&eq(b,"cde",3),"real disk read_at");checkpos(disk,0);call(57,disk,0,0,0);
 out("VPOSITIONED bytes/offset/mode/stream/append/disk OK\n");
 long memory=call(222,0,8192,3,0x22);require(memory>0&&call(226,memory+4096,4096,0,0)==0,"fault boundary");unsigned char*tail=(void*)(memory+4096-2);tail[0]=0x55;tail[1]=0x66;
 require(call(69,fd,(long)&(struct vec){tail,4},1,0)==-14&&tail[0]==0x55&&tail[1]==0x66,"read preflight no partial output");
 require(call(70,fd,(long)&(struct vec){tail,4},1,0)==-14&&pread(fd,b,4,0)==4&&eq(b,"abcd",4),"write copyin before mutation");checkpos(fd,2);require(call(215,memory,8192,0,0)==0,"unmap");
 for(int i=0;i<6000;i++)large[i]='q';long largefd=open("/tmp/vector-large",0xc2);require(largefd>=0,"large create");require(pwrite(largefd,large,6000,0)==4096,"bounded short write");checkpos(largefd,0);require(pread(largefd,readback,6000,0)==4096&&eq(large,readback,4096),"bounded short read");call(57,largefd,0,0,0);
 struct vec v[2]={{b,1},{(void*)1,1}};
 require(call(69,fd,(long)v,2,0)==1&&b[0]=='a',"read prefix before later fault");
 v[0]=(struct vec){"Z",1};require(call(70,fd,(long)v,2,0)==1&&pread(fd,b,2,0)==2&&eq(b,"Zb",2),"write prefix before later fault");
 require(call(69,fd,1,0,0)==0&&call(70,fd,1,0,0)==0,"empty vector ignores table");
 require(call(69,fd,1,1025,0)==-22&&call(70,fd,1,-1,0)==-22,"iov count limit");
 require(call(69,fd,1,1,0)==-14&&call(70,fd,1,1,0)==-14,"invalid iov table");
 v[0]=(struct vec){b,0x7fffffffffffffffUL};v[1]=(struct vec){b,1};
 require(call(69,fd,(long)v,2,0)==-22&&call(70,fd,(long)v,2,0)==-22,"sum exceeds ssize max");
 struct vec alias[2]={{&alias[1],8},{b,2}};
 require(call(69,fd,(long)alias,2,0)==10&&eq((char*)&alias[1],"ZbcdXY",6)&&b[0]==0&&b[1]==0,"snapshot table before output alias");
 require(call(69,fd,(long)empty,1024,0)==0&&call(70,fd,(long)empty,1024,0)==0,"maximum empty vector count");
 checkpos(fd,2);
 out("VPOSITIONED fault rollback and bounded short IO OK\n");
 long child=call(220,17,0,0,0);require(child>=0,"fork");if(!child){require(pwrite(duplicate,"K",1,0)==1&&pread(fd,b,1,0)==1&&b[0]=='K',"child positioned IO");checkpos(fd,2);end(0);}int status;require(call(260,child,(long)&status,0,0)==child&&status==0,"reap child");checkpos(fd,2);require(pread(fd,b,1,0)==1&&b[0]=='K',"shared file content across fork");
 out("VPOSITIONED fork shared description invariants OK\nVPOSITIONED PROBE COMPLETE\n");end(0);
}
