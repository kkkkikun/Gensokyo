/* Original FCC probe. Integer C avoids compiler FP compares changing FCC. */
typedef unsigned long word;
static long call(long n,long x0,long x1,long x2,long x3) {
 register long a0 asm("$a0")=x0,a1 asm("$a1")=x1,a2 asm("$a2")=x2,a3 asm("$a3")=x3;
 register long a4 asm("$a4")=0,a5 asm("$a5")=0,a7 asm("$a7")=n;
 asm volatile("syscall 0":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");
 return a0;
}
static void out(const char*s){long n=0;while(s[n])++n;call(64,1,(long)s,n,0);}
__attribute__((noreturn))static void end(long code){call(93,code,0,0,0);for(;;){}}
static void require(int ok,const char*s){if(!ok){out(s);end(99);}}
static void set_fcc(word mask) {
 asm volatile("movgr2cf $fcc0, %0"::"r"((mask>>0)&1));
 asm volatile("movgr2cf $fcc1, %0"::"r"((mask>>1)&1));
 asm volatile("movgr2cf $fcc2, %0"::"r"((mask>>2)&1));
 asm volatile("movgr2cf $fcc3, %0"::"r"((mask>>3)&1));
 asm volatile("movgr2cf $fcc4, %0"::"r"((mask>>4)&1));
 asm volatile("movgr2cf $fcc5, %0"::"r"((mask>>5)&1));
 asm volatile("movgr2cf $fcc6, %0"::"r"((mask>>6)&1));
 asm volatile("movgr2cf $fcc7, %0"::"r"((mask>>7)&1));
}
static word get_fcc(void){word result=0,bit;
 asm volatile("movcf2gr %0, $fcc0":"=r"(bit));result|=bit<<0;
 asm volatile("movcf2gr %0, $fcc1":"=r"(bit));result|=bit<<1;
 asm volatile("movcf2gr %0, $fcc2":"=r"(bit));result|=bit<<2;
 asm volatile("movcf2gr %0, $fcc3":"=r"(bit));result|=bit<<3;
 asm volatile("movcf2gr %0, $fcc4":"=r"(bit));result|=bit<<4;
 asm volatile("movcf2gr %0, $fcc5":"=r"(bit));result|=bit<<5;
 asm volatile("movcf2gr %0, $fcc6":"=r"(bit));result|=bit<<6;
 asm volatile("movcf2gr %0, $fcc7":"=r"(bit));result|=bit<<7;
 return result;
}
__attribute__((noreturn))void _start(void) {
#if MODE == 1 || MODE == 2
 set_fcc(255);out("FCC DIRTY ALL EIGHT SET\n");
 require(get_fcc()==255,"FCC FAIL dirty File preserve\n");
#if MODE == 1
 *(volatile long*)0x20000000=1;
#else
 for(;;)asm volatile("":::"memory");
#endif
#elif MODE == 3
 require(get_fcc()==0,"FCC FAIL fresh state leaked\n");out("FCC FRESH ZERO OK\n");
#else
 require(get_fcc()==0,"FCC FAIL initial state\n");
 for(word bit=1;bit<256;bit<<=1){
  set_fcc(bit);call(172,0,0,0,0);require(get_fcc()==bit,"FCC FAIL direct resume\n");
  call(124,0,0,0,0);require(get_fcc()==bit,"FCC FAIL yield resume\n");
 }
 set_fcc(170);out("FCC FILE PRESERVE\n");require(get_fcc()==170,"FCC FAIL File resume\n");
 long child=call(220,17,0,0,0);require(child>=0,"FCC FAIL fork\n");
 if(!child){
  require(get_fcc()==170,"FCC FAIL inheritance\n");
  set_fcc(85);call(124,0,0,0,0);require(get_fcc()==85,"FCC FAIL child resume\n");end(0);
 }
 int status=-1;require(call(260,child,(long)&status,0,0)==child&&status==0,"FCC FAIL wait\n");
 require(get_fcc()==170,"FCC FAIL parent isolation\n");
 out("FCC ALL EIGHT RESUME/FORK ISOLATION OK\n");
#endif
 end(0);
}

