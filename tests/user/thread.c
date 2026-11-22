/* Original syscall-registration/lifecycle probe, not an upstream score. */
typedef unsigned long word;
struct head {word next;long offset;word pending;};
static struct head parent_head,child_head,ack_head;
static long call(long n,long x0,long x1,long x2){
    register long a0 __asm__("a0")=x0,a1 __asm__("a1")=x1,a2 __asm__("a2")=x2,a3 __asm__("a3")=0,a4 __asm__("a4")=0,a5 __asm__("a5")=0,a7 __asm__("a7")=n;
    __asm__ volatile("ecall":"+r"(a0):"r"(a1),"r"(a2),"r"(a3),"r"(a4),"r"(a5),"r"(a7):"memory");return a0;
}
static void out(const char *p){long n=0;while(p[n])++n;call(64,1,(long)p,n);}
__attribute__((noreturn)) static void end(long status){call(94,status,0,0);for(;;){}}
static void require(int good,const char *message){if(!good){out(message);end(99);}}
static void wait_for(long child,int expected){int status=-1;require(child>0&&call(260,child,(long)&status,0)==child&&status==expected,"THREAD FAIL child wait\n");}
__attribute__((noreturn)) void _start(void){
    long pid=call(172,0,0,0);int tid_value=77;
    require(pid>0 && call(178,0,0,0)==pid,"THREAD FAIL actual tid\n");
    require(call(96,(long)&tid_value,0,0)==pid && tid_value==77,"THREAD FAIL tid registration/store\n");
    word pointer=99,length=99;
    require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==0 && length==24,"THREAD FAIL initial robust state\n");
    parent_head.next=(word)&parent_head;parent_head.offset=-8;parent_head.pending=0;
    child_head.next=(word)&child_head;child_head.offset=-8;child_head.pending=0;
    ack_head.next=(word)&ack_head;ack_head.offset=-8;ack_head.pending=0;
    require(call(99,(long)&parent_head,23,0)==-22,"THREAD FAIL bad robust size\n");
    require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==0,"THREAD FAIL bad-size mutation\n");
    require(call(99,(long)&parent_head,24,0)==0,"THREAD FAIL register head\n");
    require(call(100,pid,(long)&pointer,(long)&length)==0 && pointer==(word)&parent_head && length==24,"THREAD FAIL retained robust state\n");
    pointer=123;length=456;
    require(call(100,2147483647,(long)&pointer,(long)&length)==-3 && pointer==123 && length==456,"THREAD FAIL missing tid\n");
    require(call(100,0,(long)&pointer,1)==-14 && pointer==123,"THREAD FAIL bad length pointer ordering\n");
    length=456;
    require(call(100,0,1,(long)&length)==-14 && length==24,"THREAD FAIL length-first copy order\n");
    require(call(99,(long)&child_head,22,0)==-22,"THREAD FAIL replacement size\n");
    require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==(word)&parent_head,"THREAD FAIL replacement corrupted state\n");
    out("THREAD real tid, stored head, size errors and output ordering OK\n");
    long child=call(220,17,0,0);require(child>=0,"THREAD FAIL fork\n");
    if(child==0){
        long own=call(178,0,0,0);require(own!=pid && own==call(172,0,0,0),"THREAD FAIL child tid\n");
        require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==0,"THREAD FAIL inherited registration\n");
        require(call(100,pid,(long)&pointer,(long)&length)==0 && pointer==(word)&parent_head,"THREAD FAIL parent query\n");
        require(call(99,(long)&child_head,24,0)==0 && call(96,1,0,0)==own,"THREAD FAIL child registration\n");
        /* Every deferred syscall may schedule another ready task. Wait for a
           real parent acknowledgement rather than assuming a whole slice. */
        int seen=0;
        for(int i=0;i<64;++i){require(call(100,pid,(long)&pointer,(long)&length)==0,"THREAD FAIL acknowledgement query\n");if(pointer==(word)&ack_head){seen=1;break;}call(124,0,0,0);}
        require(seen,"THREAD FAIL parent acknowledgement\n");
        require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==(word)&child_head,"THREAD FAIL child scheduling state\n");
        end(7);
    }
    int seen=0;
    for(int i=0;i<64;++i){require(call(100,child,(long)&pointer,(long)&length)==0,"THREAD FAIL other task query\n");if(pointer==(word)&child_head){seen=1;break;}call(124,0,0,0);}
    require(seen,"THREAD FAIL child registration not observed\n");
    require(call(100,0,(long)&pointer,(long)&length)==0 && pointer==(word)&parent_head,"THREAD FAIL child changed parent registration\n");
    require(call(99,(long)&ack_head,24,0)==0,"THREAD FAIL parent acknowledgement registration\n");
    wait_for(child,7<<8);
    require(call(100,child,(long)&pointer,(long)&length)==-3,"THREAD FAIL reaped task query\n");
    out("THREAD fork isolation, cross-task query and slice persistence OK\n");
    child=call(220,17,0,0);require(child>=0,"THREAD FAIL invalid-head fork\n");
    if(child==0){require(call(99,1,24,0)==0,"THREAD FAIL eager head validation\n");end(0);}
    wait_for(child,0);
    child=call(220,17,0,0);require(child>=0,"THREAD FAIL cycle fork\n");
    if(child==0){word node=(word)&node;struct head cycle={(word)&node,0,0};require(call(99,(long)&cycle,24,0)==0,"THREAD FAIL cycle register\n");end(0);}
    wait_for(child,0);
    require(call(99,0,24,0)==0 && call(100,0,(long)&pointer,(long)&length)==0 && pointer==0,"THREAD FAIL unregister\n");
    require(call(96,0,0,0)==pid,"THREAD FAIL clear registration removal\n");
    out("THREAD invalid user head, bounded cycle and unregister cleanup OK\n");
    out("THREAD PROBE COMPLETE\n");end(0);
}
