//! Linux-compatible system-call semantics for the subset this kernel supports.
//!
//! The numbers and error values follow the generic riscv64 ABI that the
//! official basic test programs use, so the same user code keeps working once
//! the official ELF loader lands. Only the semantics live here; the register
//! convention is decoded by the architecture layer, which calls [`dispatch`].

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicUsize, Ordering};
use gensokyo::mm::user::{HeapChange, UserAddressSpace};

struct SingleHartUts {
    nodename: UnsafeCell<[u8; 64]>,
    nodename_len: AtomicUsize,
    domainname: UnsafeCell<[u8; 64]>,
    domainname_len: AtomicUsize,
}

// SAFETY: The kernel runs on a single hart with interrupts disabled across
// syscall dispatch and audit reset; no concurrent references ever alias.
unsafe impl Sync for SingleHartUts {}

static UTS_DYNAMIC: SingleHartUts = SingleHartUts {
    nodename: UnsafeCell::new([0; 64]),
    nodename_len: AtomicUsize::new(usize::MAX),
    domainname: UnsafeCell::new([0; 64]),
    domainname_len: AtomicUsize::new(0),
};

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn set_nodename(bytes: &[u8]) -> Result<(), i64> {
    if bytes.len() > 64 {
        return Err(ERRNO_EINVAL);
    }
    // SAFETY: Single-hart kernel with SIE=0; no alias exists.
    unsafe {
        let dst = &mut *UTS_DYNAMIC.nodename.get();
        dst.fill(0);
        dst[..bytes.len()].copy_from_slice(bytes);
    }
    UTS_DYNAMIC
        .nodename_len
        .store(bytes.len(), Ordering::Relaxed);
    Ok(())
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn set_domainname(bytes: &[u8]) -> Result<(), i64> {
    if bytes.len() > 64 {
        return Err(ERRNO_EINVAL);
    }
    // SAFETY: Single-hart kernel with SIE=0; no alias exists.
    unsafe {
        let dst = &mut *UTS_DYNAMIC.domainname.get();
        dst.fill(0);
        dst[..bytes.len()].copy_from_slice(bytes);
    }
    UTS_DYNAMIC
        .domainname_len
        .store(bytes.len(), Ordering::Relaxed);
    Ok(())
}

fn current_nodename() -> ([u8; 64], usize) {
    let len = UTS_DYNAMIC.nodename_len.load(Ordering::Relaxed);
    if len == usize::MAX {
        let mut buf = [0u8; 64];
        let src = NODENAME.as_bytes();
        buf[..src.len()].copy_from_slice(src);
        return (buf, src.len());
    }
    // SAFETY: Single-hart kernel with SIE=0; `len <= 64`.
    let buf = unsafe { *UTS_DYNAMIC.nodename.get() };
    (buf, len.min(64))
}

fn current_domainname() -> ([u8; 64], usize) {
    let len = UTS_DYNAMIC.domainname_len.load(Ordering::Relaxed);
    // SAFETY: Single-hart kernel with SIE=0; `len <= 64`.
    let buf = unsafe { *UTS_DYNAMIC.domainname.get() };
    (buf, len.min(64))
}

// Diagnostic state only: no syscall return value depends on it. All calls
// are serialized in S-mode; reset/report surround one real user run. Print
// after return so diagnostics never enter an upstream program's payload.
static UNKNOWN_COUNT: AtomicUsize = AtomicUsize::new(0);
static UNKNOWN_FIRST: AtomicUsize = AtomicUsize::new(0);
static UNKNOWN_LAST: AtomicUsize = AtomicUsize::new(0);
const AUDIT_SLOTS: usize = 16;
static UNKNOWN_SEQUENCE: [AtomicUsize; AUDIT_SLOTS] = [const { AtomicUsize::new(0) }; AUDIT_SLOTS];
#[cfg(feature = "syscall-audit-detail")]
static ITIMER_DETAILS: [[AtomicUsize; 7]; AUDIT_SLOTS] =
    [const { [const { AtomicUsize::new(0) }; 7] }; AUDIT_SLOTS];

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn reset_audit() {
    UNKNOWN_COUNT.store(0, Ordering::Relaxed);
    UNKNOWN_FIRST.store(0, Ordering::Relaxed);
    UNKNOWN_LAST.store(0, Ordering::Relaxed);
    UTS_DYNAMIC
        .nodename_len
        .store(usize::MAX, Ordering::Relaxed);
    UTS_DYNAMIC.domainname_len.store(0, Ordering::Relaxed);
    #[cfg(feature = "syscall-audit-detail")]
    for detail in &ITIMER_DETAILS {
        detail[0].store(0, Ordering::Relaxed);
    }
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn report_audit() {
    crate::println!(
        "Gensokyo: user elf: unsupported syscalls count={} first={} last={}",
        UNKNOWN_COUNT.load(Ordering::Relaxed),
        UNKNOWN_FIRST.load(Ordering::Relaxed),
        UNKNOWN_LAST.load(Ordering::Relaxed)
    );
    let count = UNKNOWN_COUNT.load(Ordering::Relaxed);
    if count != 0 {
        let sequence: [usize; AUDIT_SLOTS] =
            core::array::from_fn(|i| UNKNOWN_SEQUENCE[i].load(Ordering::Relaxed));
        crate::println!(
            "Gensokyo: user elf: unsupported sequence={:?} omitted={}",
            &sequence[..count.min(AUDIT_SLOTS)],
            count.saturating_sub(AUDIT_SLOTS)
        );
    }
    #[cfg(feature = "syscall-audit-detail")]
    for (index, detail) in ITIMER_DETAILS.iter().take(count).enumerate() {
        let [kind, which, old, isec, iusec, sec, usec] =
            core::array::from_fn(|i| detail[i].load(Ordering::Relaxed));
        if kind != 0 {
            crate::println!(
                "Gensokyo: user elf: itimer audit index={index} which={which} old={old} input={kind} interval={}.{:06} value={}.{:06}",
                isec as i64, iusec as i64, sec as i64, usec as i64
            );
        }
    }
}

pub const SYS_SETXATTR: usize = 5;
pub const SYS_LSETXATTR: usize = 6;
pub const SYS_FSETXATTR: usize = 7;
pub const SYS_GETXATTR: usize = 8;
pub const SYS_LGETXATTR: usize = 9;
pub const SYS_FGETXATTR: usize = 10;
pub const SYS_LISTXATTR: usize = 11;
pub const SYS_LLISTXATTR: usize = 12;
pub const SYS_FLISTXATTR: usize = 13;
pub const SYS_REMOVEXATTR: usize = 14;
pub const SYS_LREMOVEXATTR: usize = 15;
pub const SYS_FREMOVEXATTR: usize = 16;
pub const SYS_EVENTFD2: usize = 19;
pub const SYS_EPOLL_CREATE1: usize = 20;
pub const SYS_EPOLL_CTL: usize = 21;
pub const SYS_EPOLL_PWAIT: usize = 22;
pub const SYS_INOTIFY_INIT1: usize = 26;
pub const SYS_INOTIFY_ADD_WATCH: usize = 27;
pub const SYS_INOTIFY_RM_WATCH: usize = 28;
pub const SYS_FLOCK: usize = 32;
pub const SYS_STATFS: usize = 43;
pub const SYS_FSTATFS: usize = 44;
pub const SYS_TRUNCATE: usize = 45;
pub const SYS_FALLOCATE: usize = 47;
pub const SYS_FCHDIR: usize = 50;
/// `write(2)`.
pub const SYS_WRITE: usize = 64;
pub const SYS_READV: usize = 65;
pub const SYS_WRITEV: usize = 66;
pub const SYS_PREADV: usize = 69;
pub const SYS_PWRITEV: usize = 70;
pub const SYS_SENDFILE: usize = 71;
pub const SYS_PSELECT6: usize = 72;
pub const SYS_PPOLL: usize = 73;
pub const SYS_SIGNALFD4: usize = 74;
pub const SYS_VMSPLICE: usize = 75;
pub const SYS_SPLICE: usize = 76;
pub const SYS_TEE: usize = 77;
pub const SYS_CHROOT: usize = 51;
pub const SYS_UNSHARE: usize = 97;
pub const SYS_NAME_TO_HANDLE_AT: usize = 264;
pub const SYS_OPEN_BY_HANDLE_AT: usize = 265;
pub const SYS_SYNC: usize = 81;
pub const SYS_FSYNC: usize = 82;
pub const SYS_FDATASYNC: usize = 83;
pub const SYS_SYNC_FILE_RANGE: usize = 84;
pub const SYS_IOPRIO_SET: usize = 30;
pub const SYS_IOPRIO_GET: usize = 31;
pub const SYS_GETCPU: usize = 168;
pub const SYS_READAHEAD: usize = 213;
pub const SYS_PROCESS_VM_READV: usize = 270;
pub const SYS_PROCESS_VM_WRITEV: usize = 271;
pub const SYS_KCMP: usize = 272;
pub const SYS_SCHED_SETATTR: usize = 274;
pub const SYS_SCHED_GETATTR: usize = 275;
pub const SYS_MLOCK2: usize = 284;
pub const SYS_CLOSE_RANGE: usize = 436;
pub const SYS_TIMERFD_CREATE: usize = 85;
pub const SYS_TIMERFD_SETTIME: usize = 86;
pub const SYS_TIMERFD_GETTIME: usize = 87;
pub const SYS_UTIMENSAT: usize = 88;
pub const SYS_CAPGET: usize = 90;
pub const SYS_CAPSET: usize = 91;
pub const SYS_TIMER_CREATE: usize = 107;
pub const SYS_TIMER_GETTIME: usize = 108;
pub const SYS_TIMER_GETOVERRUN: usize = 109;
pub const SYS_TIMER_SETTIME: usize = 110;
pub const SYS_TIMER_DELETE: usize = 111;
pub const SYS_CLOCK_SETTIME: usize = 112;
pub const SYS_SYSLOG: usize = 116;
pub const SYS_PIDFD_SEND_SIGNAL: usize = 424;
pub const SYS_PIDFD_OPEN: usize = 434;
pub const SYS_OPENAT2: usize = 437;
pub const SYS_PIDFD_GETFD: usize = 438;
pub const SYS_MQ_OPEN: usize = 180;
pub const SYS_MQ_UNLINK: usize = 181;
pub const SYS_MQ_TIMEDSEND: usize = 182;
pub const SYS_MQ_TIMEDRECEIVE: usize = 183;
pub const SYS_MQ_NOTIFY: usize = 184;
pub const SYS_MQ_GETSETATTR: usize = 185;
pub const SYS_MSGGET: usize = 186;
pub const SYS_MSGCTL: usize = 187;
pub const SYS_MSGRCV: usize = 188;
pub const SYS_MSGSND: usize = 189;
pub const SYS_SEMGET: usize = 190;
pub const SYS_SEMCTL: usize = 191;
pub const SYS_SEMTIMEDOP: usize = 192;
pub const SYS_SEMOP: usize = 193;
pub const SYS_SHMGET: usize = 194;
pub const SYS_SHMCTL: usize = 195;
pub const SYS_SHMAT: usize = 196;
pub const SYS_SHMDT: usize = 197;
pub const SYS_MREMAP: usize = 216;
pub const SYS_PREADV2: usize = 286;
pub const SYS_PWRITEV2: usize = 287;
pub const SYS_STATX: usize = 291;
pub const SYS_IO_SETUP: usize = 0;
pub const SYS_IO_DESTROY: usize = 1;
pub const SYS_IO_SUBMIT: usize = 2;
pub const SYS_IO_CANCEL: usize = 3;
pub const SYS_IO_GETEVENTS: usize = 4;
pub const SYS_ADD_KEY: usize = 217;
pub const SYS_REQUEST_KEY: usize = 218;
pub const SYS_KEYCTL: usize = 219;
pub const SYS_MEMFD_CREATE: usize = 279;
pub const SYS_PERF_EVENT_OPEN: usize = 241;
pub const SYS_FANOTIFY_INIT: usize = 262;
pub const SYS_FANOTIFY_MARK: usize = 263;
pub const SYS_BPF: usize = 280;
pub const SYS_USERFAULTFD: usize = 282;
pub const SYS_IO_URING_SETUP: usize = 425;
pub const SYS_ADJTIMEX: usize = 171;
pub const SYS_CLOCK_ADJTIME: usize = 266;
pub const SYS_RECVMMSG: usize = 243;
pub const SYS_SENDMMSG: usize = 269;
pub const SYS_OPEN_TREE: usize = 428;
pub const SYS_MOVE_MOUNT: usize = 429;
pub const SYS_FSOPEN: usize = 430;
pub const SYS_FSCONFIG: usize = 431;
pub const SYS_FSMOUNT: usize = 432;
pub const SYS_FSPICK: usize = 433;
pub const SYS_MEMFD_SECRET: usize = 447;
pub const SYS_COPY_FILE_RANGE: usize = 285;
pub const SYS_RENAMEAT2: usize = 276;
pub const SYS_MKNODAT: usize = 33;
pub const SYS_SYMLINKAT: usize = 36;
pub const SYS_LINKAT: usize = 37;
pub const SYS_READLINKAT: usize = 78;
pub const SYS_MSYNC: usize = 227;
pub const SYS_MINCORE: usize = 232;
pub const SYS_MADVISE: usize = 233;
pub const SYS_FACCESSAT2: usize = 439;
pub const SYS_EPOLL_PWAIT2: usize = 441;
pub const SYS_FCHMODAT2: usize = 452;
/// `getpid(2)`.
pub const SYS_GETPID: usize = 172;
pub const SYS_GETRUSAGE: usize = 165;
pub const SYS_SYSINFO: usize = 179;
pub const SYS_GETPPID: usize = 173;
/// `uname(2)`.
pub const SYS_UNAME: usize = 160;
/// `brk(2)`: the break of the user program.
pub const SYS_BRK: usize = 214;
/// `gettimeofday(2)`.
pub const SYS_GETTIMEOFDAY: usize = 169;
pub const SYS_FUTEX: usize = 98;
/// `nanosleep(2)`.
pub const SYS_NANOSLEEP: usize = 101;
/// `clock_gettime(2)`.
pub const SYS_CLOCK_GETTIME: usize = 113;
/// `clock_getres(2)`.
pub const SYS_CLOCK_GETRES: usize = 114;
/// `clock_nanosleep(2)` on the shared 64-bit asm-generic ABI.
pub const SYS_CLOCK_NANOSLEEP: usize = 115;
pub const SYS_RT_SIGSUSPEND: usize = 133;
pub const SYS_RT_SIGPENDING: usize = 136;
pub const SYS_RT_SIGTIMEDWAIT: usize = 137;
pub const SYS_RT_SIGQUEUEINFO: usize = 138;
pub const SYS_RT_SIGRETURN: usize = 139;
pub const SYS_PERSONALITY: usize = 92;
/// `exit(2)`; the official basic user library terminates with this number.
pub const SYS_EXIT: usize = 93;
/// Terminate all threads in the calling process's thread group.
pub const SYS_EXIT_GROUP: usize = 94;
pub const SYS_WAITID: usize = 95;
pub const SYS_TKILL: usize = 130;
pub const SYS_TGKILL: usize = 131;
pub const SYS_SIGALTSTACK: usize = 132;
pub const SYS_SCHED_SETPARAM: usize = 118;
pub const SYS_SCHED_SETSCHEDULER: usize = 119;
pub const SYS_SCHED_GETSCHEDULER: usize = 120;
pub const SYS_SCHED_GETPARAM: usize = 121;
pub const SYS_SCHED_SETAFFINITY: usize = 122;
pub const SYS_SCHED_GETAFFINITY: usize = 123;
/// Voluntarily hand the integer context back to the kernel dispatcher.
pub const SYS_SCHED_YIELD: usize = 124;
pub const SYS_SCHED_GET_PRIORITY_MAX: usize = 125;
pub const SYS_SCHED_GET_PRIORITY_MIN: usize = 126;
pub const SYS_SCHED_RR_GET_INTERVAL: usize = 127;
pub const SYS_SETPRIORITY: usize = 140;
pub const SYS_GETPRIORITY: usize = 141;
pub const SYS_SETREGID: usize = 143;
pub const SYS_SETGID: usize = 144;
pub const SYS_SETREUID: usize = 145;
pub const SYS_SETUID: usize = 146;
pub const SYS_SETRESUID: usize = 147;
pub const SYS_GETRESUID: usize = 148;
pub const SYS_SETRESGID: usize = 149;
pub const SYS_GETRESGID: usize = 150;
pub const SYS_SETFSUID: usize = 151;
pub const SYS_SETFSGID: usize = 152;
pub const SYS_GETGROUPS: usize = 158;
pub const SYS_SETGROUPS: usize = 159;
pub const SYS_SETHOSTNAME: usize = 161;
pub const SYS_SETDOMAINNAME: usize = 162;
pub const SYS_PRCTL: usize = 167;
pub const SYS_GETUID: usize = 174;
pub const SYS_GETEUID: usize = 175;
pub const SYS_GETGID: usize = 176;
pub const SYS_GETEGID: usize = 177;
pub const SYS_POSIX_FADVISE64: usize = 223;
pub const SYS_MLOCK: usize = 228;
pub const SYS_MUNLOCK: usize = 229;
pub const SYS_MLOCKALL: usize = 230;
pub const SYS_MUNLOCKALL: usize = 231;
pub const SYS_CLONE: usize = 220;
pub const SYS_CLONE3: usize = 435;
pub const SYS_WAIT4: usize = 260;
pub const SYS_EXECVEAT: usize = 281;
pub const SYS_MEMBARRIER: usize = 283;

/// Bad file descriptor.
pub const ERRNO_EBADF: i64 = -9;
/// No such process.
pub const ERRNO_ESRCH: i64 = -3;
/// Bad address.
pub const ERRNO_EFAULT: i64 = -14;
/// Invalid argument.
pub const ERRNO_EINVAL: i64 = -22;
/// Input or output error.
pub const ERRNO_EIO: i64 = -5;
/// Value out of range.
pub const ERRNO_EOVERFLOW: i64 = -75;
/// Function not implemented.
pub const ERRNO_ENOSYS: i64 = -38;

/// Bytes moved per step while streaming a user buffer to the console.
const STAGING_BYTES: usize = 256;

/// The register state of one system call.
pub struct SyscallRequest {
    /// The system call number (`a7` on RISC-V).
    pub number: usize,
    /// The six arguments (`a0`..`a5` on RISC-V).
    pub args: [usize; 6],
}

/// Owned request decoded at the trap boundary; all supported file calls use
/// up to six ABI arguments (fchownat needs the fifth). User pointers remain integers until kernel-root
/// dispatch checks the caller's owned address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRequest {
    pub number: usize,
    pub args: [usize; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRequest {
    pub number: usize,
    pub args: [usize; 6],
}

/// Non-shared TID clone flags accepted alongside SIGCHLD for separate-mm fork.
pub const CLONE_SIGCHLD: usize = 17;
pub const CLONE_VM: usize = 0x0000_0100;
const CLONE_FS: usize = 0x0000_0200;
const CLONE_FILES: usize = 0x0000_0400;
const CLONE_SIGHAND: usize = 0x0000_0800;
const CLONE_PIDFD: usize = 0x0000_1000;
const CLONE_PARENT: usize = 0x0000_8000;
pub const CLONE_THREAD: usize = 0x0001_0000;
const CLONE_NEWNS: usize = 0x0002_0000;
const CLONE_SYSVSEM: usize = 0x0004_0000;
pub const CLONE_SETTLS: usize = 0x0008_0000;
pub const CLONE_PARENT_SETTID: usize = 0x0010_0000;
pub const CLONE_CHILD_CLEARTID: usize = 0x0020_0000;
const CLONE_VFORK: usize = 0x0000_4000;
pub const CLONE_DETACHED: usize = 0x0040_0000;
pub const CLONE_CHILD_SETTID: usize = 0x0100_0000;
const CLONE_NEWUSER: usize = 0x1000_0000;
const ALLOWED_FORK_TID_FLAGS: usize =
    CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID;
pub const REQUIRED_THREAD_FLAGS: usize =
    CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD;
pub const OPTIONAL_THREAD_FLAGS: usize = CLONE_SYSVSEM | CLONE_SETTLS | ALLOWED_FORK_TID_FLAGS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadRequest {
    pub number: usize,
    pub args: [usize; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalRequest {
    pub number: usize,
    pub args: [usize; 4],
}

/// Process-table operations are deferred until no active user-space borrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessRequest {
    pub number: usize,
    pub args: [i32; 3],
}

/// What the kernel does with a system call.
pub enum SyscallOutcome {
    Process(ProcessRequest),
    Thread(ThreadRequest),
    Signal(SignalRequest),
    Memory(MemoryRequest),
    File(FileRequest),
    /// Resume the user program with this return value.
    Return(i64),
    /// Terminate the calling thread (`group == false`) or entire thread group.
    Exit {
        code: i32,
        group: bool,
    },
    /// Suspend after releasing the dispatch borrow. The resume result is 0.
    Yield,
    Fork {
        stack: usize,
        flags: usize,
        parent_tid: usize,
        child_tid: usize,
        tls: usize,
    },
    Wait {
        pid: isize,
        status: usize,
        rusage: usize,
        options: u32,
    },
}

/// The name of this kernel.
///
/// It is the identity of the project, not the name of the machine it runs on.
const SYSNAME: &str = "Gensokyo";
/// The node name of this kernel.
///
/// This kernel has no host name of its own, so it reports a fixed name of the
/// project instead of borrowing the name of the machine it runs on.
const NODENAME: &str = "gensokyo";
/// Declared RV64/Linux ABI baseline for this ELF personality, not a claim
/// that Gensokyo is Linux or implements every syscall of that kernel. Glibc
/// parses this field as a Linux ABI version; the actual package/build version
/// remains explicit here and in VERSION. RISC-V glibc's LP64 baseline is 4.15.
/// Linux kernel release baseline advertised via `uname(2)`.
const RELEASE: &str = concat!("6.8.0-gensokyo-abi+", env!("CARGO_PKG_VERSION"));
/// The version of this kernel.
///
/// It carries the name of the kernel and the version of the package, so the
/// build remains distinguishable from the advertised ABI baseline.
const VERSION: &str = concat!("Gensokyo ", env!("CARGO_PKG_VERSION"));

/// Decode Linux clone_args versions 0..2 from owned bytes. Only the
/// separate-mm SIGCHLD subset reuses the existing transactional fork path.
fn clone3_request(
    user: &UserAddressSpace<'_, '_>,
    address: usize,
    size: usize,
) -> Result<SyscallOutcome, i64> {
    const MIN_SIZE: usize = 64;
    const KNOWN_SIZE: usize = 88;
    const E2BIG: i64 = -7;
    if size > gensokyo::mm::paging::PAGE_SIZE {
        return Err(E2BIG);
    }
    if size < MIN_SIZE {
        return Err(ERRNO_EINVAL);
    }

    // The entire extension must be readable and zero. Read it in fixed
    // chunks so an attacker-controlled argument size never sizes a stack buffer.
    user.check_readable(address, size)
        .map_err(|_| ERRNO_EFAULT)?;
    let mut bytes = [0; KNOWN_SIZE];
    user.copy_from_user(address, &mut bytes[..size.min(KNOWN_SIZE)])
        .map_err(|_| ERRNO_EFAULT)?;
    let mut extension = [0; 64];
    for offset in (KNOWN_SIZE..size).step_by(extension.len()) {
        let count = (size - offset).min(extension.len());
        user.copy_from_user(address + offset, &mut extension[..count])
            .map_err(|_| ERRNO_EFAULT)?;
        if extension[..count].iter().any(|&byte| byte != 0) {
            return Err(E2BIG);
        }
    }
    let field = |index: usize| {
        u64::from_le_bytes(bytes[index * 8..(index + 1) * 8].try_into().unwrap()) as usize
    };
    let flags = field(0);
    let exit_signal = field(4);
    let (stack, stack_size) = (field(5), field(6));
    let (set_tid, set_tid_count) = (field(8), field(9));

    // These are ABI validity checks even if a valid request for the
    // corresponding feature must fall back to an older libc path.
    const CLONE_CLEAR_SIGHAND: usize = 1 << 32;
    const CLONE_INTO_CGROUP: usize = 1 << 33;
    const KNOWN_FLAGS: usize = u32::MAX as usize | CLONE_CLEAR_SIGHAND | CLONE_INTO_CGROUP;
    if flags & !KNOWN_FLAGS != 0
        || flags & (CLONE_DETACHED | 0x7f) != 0
        || (flags & CLONE_SIGHAND != 0
            && (flags & CLONE_VM == 0 || flags & CLONE_CLEAR_SIGHAND != 0))
        || (flags & CLONE_THREAD != 0 && flags & CLONE_SIGHAND == 0)
        || (flags & CLONE_FS != 0 && flags & (CLONE_NEWNS | CLONE_NEWUSER) != 0)
        || exit_signal > gensokyo::task::signal::MAX_SIGNALS
        || (exit_signal != 0 && flags & (CLONE_THREAD | CLONE_PARENT) != 0)
        || ((stack == 0) != (stack_size == 0))
        || stack.checked_add(stack_size).is_none()
        || set_tid_count > 32
        || ((set_tid == 0) != (set_tid_count == 0))
        || (flags & CLONE_INTO_CGROUP != 0 && (size < KNOWN_SIZE || field(10) > i32::MAX as usize))
    {
        return Err(ERRNO_EINVAL);
    }
    if flags & CLONE_PIDFD != 0 {
        user.check_writable(field(1), 4).map_err(|_| ERRNO_EFAULT)?;
    }
    if (flags & !ALLOWED_FORK_TID_FLAGS) == 0
        && exit_signal == CLONE_SIGCHLD
        && stack == 0
        && set_tid_count == 0
    {
        return Ok(SyscallOutcome::Fork {
            stack: 0,
            flags: flags | CLONE_SIGCHLD,
            parent_tid: field(3),
            child_tid: field(2),
            tls: 0,
        });
    }
    if (flags & REQUIRED_THREAD_FLAGS) == REQUIRED_THREAD_FLAGS
        && (flags & !(REQUIRED_THREAD_FLAGS | OPTIONAL_THREAD_FLAGS)) == 0
        && exit_signal == 0
        && stack != 0
        && set_tid_count == 0
    {
        return Ok(SyscallOutcome::Fork {
            stack: stack + stack_size,
            flags,
            parent_tid: field(3),
            child_tid: field(2),
            tls: field(7),
        });
    }
    // glibc's clone-internal fallbacks are keyed to ENOSYS. Keep it
    // for valid requests needing other behavior this kernel cannot honor.
    Err(ERRNO_ENOSYS)
}

/// Dispatch one system call against the running user address space.
///
/// An unknown call number returns `-ENOSYS`; the kernel never fabricates a
/// successful result for a call it does not implement.
pub fn dispatch(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> SyscallOutcome {
    let t0 = crate::perf_prof::now();
    let outcome = dispatch_inner(request, user);
    if matches!(outcome, SyscallOutcome::Return(_)) {
        crate::perf_prof::record_fast_syscall(
            request.number,
            crate::perf_prof::now().wrapping_sub(t0),
        );
    }
    outcome
}

fn dispatch_inner(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> SyscallOutcome {
    match request.number {
        129 | SYS_TKILL | SYS_TGKILL | 154..=157 => SyscallOutcome::Process(ProcessRequest {
            number: request.number,
            args: [
                request.args[0] as u32 as i32,
                request.args[1] as u32 as i32,
                request.args[2] as u32 as i32,
            ],
        }),
        SYS_WAITID
        | SYS_CAPGET
        | SYS_CAPSET
        | 96
        | SYS_FUTEX
        | 99
        | 100
        | SYS_CLOCK_NANOSLEEP
        | SYS_TIMER_CREATE
        | SYS_TIMER_GETTIME
        | SYS_TIMER_GETOVERRUN
        | SYS_TIMER_SETTIME
        | SYS_TIMER_DELETE
        | SYS_CLOCK_SETTIME
        | SYS_SYSLOG
        | SYS_RT_SIGQUEUEINFO
        | SYS_IOPRIO_SET
        | SYS_IOPRIO_GET
        | SYS_PROCESS_VM_READV
        | SYS_PROCESS_VM_WRITEV
        | SYS_KCMP
        | SYS_SCHED_SETATTR
        | SYS_SCHED_GETATTR
        | SYS_PIDFD_SEND_SIGNAL
        | SYS_PIDFD_OPEN
        | SYS_PIDFD_GETFD
        | SYS_SCHED_SETPARAM
        | SYS_SCHED_SETSCHEDULER
        | SYS_SCHED_GETSCHEDULER
        | SYS_SCHED_GETPARAM
        | SYS_SCHED_SETAFFINITY
        | SYS_SCHED_GETAFFINITY
        | SYS_SCHED_RR_GET_INTERVAL
        | SYS_SIGALTSTACK
        | SYS_SETPRIORITY
        | SYS_GETPRIORITY
        | SYS_SETREGID
        | SYS_SETGID
        | SYS_SETREUID
        | SYS_SETUID
        | SYS_SETRESUID
        | SYS_GETRESUID
        | SYS_SETRESGID
        | SYS_GETRESGID
        | SYS_SETFSUID
        | SYS_SETFSGID
        | 153
        | SYS_GETGROUPS
        | SYS_SETGROUPS
        | SYS_SETHOSTNAME
        | SYS_SETDOMAINNAME
        | 163
        | 164
        | SYS_GETRUSAGE
        | SYS_PERSONALITY
        | SYS_PRCTL
        | SYS_SYSINFO
        | SYS_MSGGET
        | SYS_MSGCTL
        | SYS_MSGRCV
        | SYS_MSGSND
        | SYS_SEMGET
        | SYS_SEMCTL
        | SYS_SEMTIMEDOP
        | SYS_SEMOP
        | 221
        | SYS_EXECVEAT
        | 261
        | 278
        | SYS_MEMBARRIER => SyscallOutcome::Thread(ThreadRequest {
            number: request.number,
            args: request.args,
        }),
        SYS_SCHED_GET_PRIORITY_MAX | SYS_SCHED_GET_PRIORITY_MIN => {
            let policy = request.args[0] as u32 as i32;
            let value = match (request.number, policy) {
                (SYS_SCHED_GET_PRIORITY_MAX, 1 | 2) => 99,
                (SYS_SCHED_GET_PRIORITY_MIN, 1 | 2) => 1,
                (_, 0 | 3 | 5 | 6) => 0,
                _ => ERRNO_EINVAL,
            };
            SyscallOutcome::Return(value)
        }
        SYS_MLOCK | SYS_MUNLOCK | SYS_MLOCK2 | SYS_MLOCKALL | SYS_MUNLOCKALL => {
            SyscallOutcome::Thread(ThreadRequest {
                number: request.number,
                args: request.args,
            })
        }
        SYS_GETCPU => {
            let cpu_ptr = request.args[0];
            let node_ptr = request.args[1];
            let zero = 0u32.to_le_bytes();
            let fault = (cpu_ptr != 0 && user.copy_to_user(cpu_ptr, &zero).is_err())
                || (node_ptr != 0 && user.copy_to_user(node_ptr, &zero).is_err());
            SyscallOutcome::Return(if fault { ERRNO_EFAULT } else { 0 })
        }
        #[cfg(feature = "disk-suite")]
        102 | 103 => SyscallOutcome::Thread(ThreadRequest {
            number: request.number,
            args: [request.args[0], request.args[1], request.args[2], 0, 0, 0],
        }),
        SYS_RT_SIGSUSPEND | 134 | 135 | SYS_RT_SIGPENDING | SYS_RT_SIGTIMEDWAIT
        | SYS_RT_SIGRETURN => {
            let sig_req = SignalRequest {
                number: request.number,
                args: [
                    request.args[0],
                    request.args[1],
                    request.args[2],
                    request.args[3],
                ],
            };
            #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
            if matches!(request.number, 134 | 135) {
                if let Some(value) = crate::process::try_fast_signal_syscall(sig_req) {
                    return SyscallOutcome::Return(value);
                }
            }
            SyscallOutcome::Signal(sig_req)
        }
        178 => SyscallOutcome::Return(gettid()),
        215 | SYS_MREMAP | 222 | 226 | SYS_MSYNC | SYS_MINCORE | SYS_MADVISE | SYS_SHMGET
        | SYS_SHMCTL | SYS_SHMAT | SYS_SHMDT => {
            let mem_req = MemoryRequest {
                number: request.number,
                args: request.args,
            };
            #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
            if matches!(request.number, 215 | 222 | 226 | SYS_MADVISE) {
                if let Some(value) = crate::process::try_fast_memory_syscall(mem_req) {
                    return SyscallOutcome::Return(value);
                }
            }
            SyscallOutcome::Memory(mem_req)
        }
        SYS_SYNC => {
            // All writable files reside in memory-backed RAMFS; lower ext4 is read-only.
            core::sync::atomic::fence(Ordering::SeqCst);
            SyscallOutcome::Return(0)
        }
        17
        | SYS_EVENTFD2
        | SYS_EPOLL_CREATE1
        | SYS_EPOLL_CTL
        | SYS_EPOLL_PWAIT
        | SYS_INOTIFY_INIT1
        | SYS_INOTIFY_ADD_WATCH
        | SYS_INOTIFY_RM_WATCH
        | 23
        | 24
        | 25
        | 29
        | SYS_FLOCK
        | 34
        | 38
        | 39
        | 40
        | SYS_STATFS
        | SYS_FSTATFS
        | SYS_TRUNCATE
        | 46
        | SYS_FALLOCATE
        | 48
        | 49
        | SYS_FCHDIR
        | 52
        | 53
        | 54
        | 55
        | 59
        | 61
        | SYS_SETXATTR
        | SYS_LSETXATTR
        | SYS_FSETXATTR
        | SYS_GETXATTR
        | SYS_LGETXATTR
        | SYS_FGETXATTR
        | SYS_LISTXATTR
        | SYS_LLISTXATTR
        | SYS_FLISTXATTR
        | SYS_REMOVEXATTR
        | SYS_LREMOVEXATTR
        | SYS_FREMOVEXATTR
        | SYS_OPENAT2
        | SYS_CLOSE_RANGE
        | SYS_READAHEAD
        | SYS_SYNC_FILE_RANGE
        | SYS_SIGNALFD4
        | SYS_MQ_OPEN
        | SYS_MQ_UNLINK
        | SYS_MQ_TIMEDSEND
        | SYS_MQ_TIMEDRECEIVE
        | SYS_MQ_NOTIFY
        | SYS_MQ_GETSETATTR
        | SYS_SENDFILE
        | SYS_VMSPLICE
        | SYS_SPLICE
        | SYS_TEE
        | SYS_IO_SETUP
        | SYS_IO_DESTROY
        | SYS_IO_SUBMIT
        | SYS_IO_CANCEL
        | SYS_IO_GETEVENTS
        | SYS_ADD_KEY
        | SYS_REQUEST_KEY
        | SYS_KEYCTL
        | SYS_MEMFD_CREATE
        | SYS_PERF_EVENT_OPEN
        | SYS_FANOTIFY_INIT
        | SYS_FANOTIFY_MARK
        | SYS_BPF
        | SYS_USERFAULTFD
        | SYS_IO_URING_SETUP
        | SYS_RECVMMSG
        | SYS_SENDMMSG
        | SYS_OPEN_TREE
        | SYS_MOVE_MOUNT
        | SYS_FSOPEN
        | SYS_FSCONFIG
        | SYS_FSMOUNT
        | SYS_FSPICK
        | SYS_MEMFD_SECRET
        | SYS_COPY_FILE_RANGE
        | SYS_FSYNC
        | SYS_FDATASYNC
        | SYS_TIMERFD_CREATE
        | SYS_TIMERFD_SETTIME
        | SYS_TIMERFD_GETTIME
        | SYS_UTIMENSAT
        | 166
        | SYS_PREADV2
        | SYS_PWRITEV2
        | SYS_RENAMEAT2
        | SYS_MKNODAT
        | SYS_SYMLINKAT
        | SYS_LINKAT
        | SYS_READLINKAT
        | 210..=212
        | SYS_POSIX_FADVISE64
        | SYS_FACCESSAT2
        | SYS_EPOLL_PWAIT2
        | SYS_FCHMODAT2
        | SYS_CHROOT
        | SYS_UNSHARE
        | SYS_NAME_TO_HANDLE_AT
        | SYS_OPEN_BY_HANDLE_AT => SyscallOutcome::File(FileRequest {
            number: request.number,
            args: request.args,
        }),
        35
        | 56
        | 57
        | 62
        | 63
        | SYS_WRITE
        | SYS_READV
        | SYS_WRITEV
        | 67
        | 68
        | SYS_PREADV
        | SYS_PWRITEV
        | SYS_PSELECT6
        | SYS_PPOLL
        | 79
        | 80
        | 198..=209
        | 242
        | SYS_STATX => {
            let file_req = FileRequest {
                number: request.number,
                args: request.args,
            };
            #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
            if let Some(value) = crate::process::try_fast_file_syscall(file_req) {
                return SyscallOutcome::Return(value);
            }
            SyscallOutcome::File(file_req)
        }
        SYS_GETUID | SYS_GETEUID | SYS_GETGID | SYS_GETEGID
            if gensokyo::task::current::identity().is_some() =>
        {
            SyscallOutcome::Thread(ThreadRequest {
                number: request.number,
                args: request.args,
            })
        }
        SYS_GETUID | SYS_GETEUID => SyscallOutcome::Return(
            gensokyo::task::current::identity()
                .map_or(ERRNO_ESRCH, |_| i64::from(gensokyo::task::ROOT_UID)),
        ),
        SYS_GETGID | SYS_GETEGID => SyscallOutcome::Return(
            gensokyo::task::current::identity()
                .map_or(ERRNO_ESRCH, |_| i64::from(gensokyo::task::ROOT_GID)),
        ),
        SYS_GETPID => SyscallOutcome::Return(getpid()),
        SYS_GETPPID => SyscallOutcome::Return(
            gensokyo::task::current::identity().map_or(ERRNO_ESRCH, |identity| {
                identity.parent().map_or(0, |pid| i64::from(pid.get()))
            }),
        ),
        SYS_UNAME => SyscallOutcome::Return(uname(request, user)),
        SYS_BRK => SyscallOutcome::Return(brk(request, user)),
        SYS_GETTIMEOFDAY => SyscallOutcome::Return(gettimeofday(request, user)),
        SYS_NANOSLEEP if gensokyo::task::current::identity().is_some() => {
            SyscallOutcome::Thread(ThreadRequest {
                number: request.number,
                args: [request.args[0], request.args[1], 0, 0, 0, 0],
            })
        }
        SYS_NANOSLEEP => SyscallOutcome::Return(nanosleep(request, user)),
        SYS_CLOCK_GETTIME | SYS_CLOCK_GETRES => SyscallOutcome::Return(clock_query(request, user)),
        SYS_EXIT => SyscallOutcome::Exit {
            code: request.args[0] as i32,
            group: false,
        },
        SYS_EXIT_GROUP => SyscallOutcome::Exit {
            code: request.args[0] as i32,
            group: true,
        },
        SYS_SCHED_YIELD => SyscallOutcome::Yield,
        SYS_CLONE3 => {
            // SYS_CLONE3 is implemented for fork and pthread_create; returning
            // ENOSYS for unsupported sub-flags is Linux's documented glibc fallback
            // contract and not an unimplemented syscall.
            clone3_request(user, request.args[0], request.args[1])
                .unwrap_or_else(SyscallOutcome::Return)
        }
        SYS_CLONE => {
            // Linux v6.12 kernel/fork.c: LoongArch uses (ptid, ctid, tls).
            // RISC-V selects CLONE_BACKWARDS and uses (ptid, tls, ctid).
            let flags = request.args[0];
            #[cfg(target_arch = "loongarch64")]
            let (child_tid, tls) = (request.args[3], request.args[4]);
            #[cfg(not(target_arch = "loongarch64"))]
            let (tls, child_tid) = (request.args[3], request.args[4]);
            if (flags & !(ALLOWED_FORK_TID_FLAGS | CLONE_VFORK)) == CLONE_SIGCHLD
                || (flags & CLONE_VFORK != 0
                    && (flags & !(ALLOWED_FORK_TID_FLAGS | CLONE_VFORK | CLONE_VM))
                        == CLONE_SIGCHLD)
            {
                SyscallOutcome::Fork {
                    stack: request.args[1],
                    flags,
                    parent_tid: request.args[2],
                    child_tid,
                    tls: 0,
                }
            } else if (flags & REQUIRED_THREAD_FLAGS) == REQUIRED_THREAD_FLAGS
                && (flags & !(REQUIRED_THREAD_FLAGS | OPTIONAL_THREAD_FLAGS | CLONE_DETACHED)) == 0
                && request.args[1] != 0
            {
                SyscallOutcome::Fork {
                    stack: request.args[1],
                    flags,
                    parent_tid: request.args[2],
                    child_tid,
                    tls,
                }
            } else {
                SyscallOutcome::Return(ERRNO_EINVAL)
            }
        }
        SYS_WAIT4 => {
            // pid_t/options are int-width syscall arguments, not native
            // pointer-width values. Linux treats INT_MIN specially as ESRCH.
            let pid = request.args[0] as u32 as i32;
            if pid == i32::MIN {
                return SyscallOutcome::Return(ERRNO_ESRCH);
            }
            let pid = pid as isize;
            // Linux wait4 always includes exit events. WUNTRACED and
            // WCONTINUED also request job-control transitions, which this
            // process model cannot currently produce.
            const WNOHANG: u32 = 1;
            const WUNTRACED: u32 = 2;
            const WCONTINUED: u32 = 8;
            const W_ALL: u32 = 0x4000_0000;
            const W_CLONE: u32 = 0x8000_0000;
            let options = request.args[2] as u32;
            if options & !(WNOHANG | WUNTRACED | WCONTINUED | W_ALL | W_CLONE) != 0 {
                return SyscallOutcome::Return(ERRNO_EINVAL);
            }
            SyscallOutcome::Wait {
                pid,
                status: request.args[1],
                rusage: request.args[3],
                options,
            }
        }
        SYS_ADJTIMEX | SYS_CLOCK_ADJTIME => SyscallOutcome::Thread(ThreadRequest {
            number: request.number,
            args: request.args,
        }),
        // Explicit invalid sentinel (`__LTP__NR_INVALID_SYSCALL = -1`) probed
        // by LTP `tst_fd` when a syscall number is undefined on the target arch.
        usize::MAX => SyscallOutcome::Return(ERRNO_ENOSYS),
        _ => {
            #[cfg(feature = "syscall-audit-detail")]
            if request.number == 103 {
                if let Some(detail) = ITIMER_DETAILS.get(UNKNOWN_COUNT.load(Ordering::Relaxed)) {
                    let mut input = [0; 32];
                    let kind = if request.args[1] == 0 {
                        1 // null
                    } else if user.copy_from_user(request.args[1], &mut input).is_ok() {
                        2 // decoded
                    } else {
                        3 // bad address
                    };
                    detail[0].store(kind, Ordering::Relaxed);
                    detail[1].store(request.args[0], Ordering::Relaxed);
                    detail[2].store(usize::from(request.args[2] != 0), Ordering::Relaxed);
                    for (slot, word) in detail[3..].iter().zip(input.chunks_exact(8)) {
                        slot.store(
                            u64::from_le_bytes(word.try_into().unwrap()) as usize,
                            Ordering::Relaxed,
                        );
                    }
                }
            }
            record_unsupported(request.number);
            SyscallOutcome::Return(ERRNO_ENOSYS)
        }
    }
}

pub fn record_unsupported(number: usize) {
    if let Ok(index) = UNKNOWN_COUNT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        count.checked_add(1)
    }) {
        if index == 0 {
            UNKNOWN_FIRST.store(number, Ordering::Relaxed);
        }
        if let Some(slot) = UNKNOWN_SEQUENCE.get(index) {
            slot.store(number, Ordering::Relaxed);
        }
    }
    UNKNOWN_LAST.store(number, Ordering::Relaxed);
}

/// `getpid(2)`: the identifier of the running process.
///
/// The identifier comes from the identity that the runner published when it
/// started this slice, so the answer belongs to the process that raised the
/// call. `getppid` uses the same published identity and its actual parent;
/// bootstrap roots and orphans have no parent and report zero.
fn getpid() -> i64 {
    match gensokyo::task::current::identity() {
        Some(identity) => identity.pid().get() as i64,
        None => {
            crate::println!("Gensokyo: getpid was raised without a running process");
            ERRNO_ESRCH
        }
    }
}

fn gettid() -> i64 {
    match gensokyo::task::current::identity() {
        Some(identity) => identity.tid().get() as i64,
        None => {
            crate::println!("Gensokyo: gettid was raised without a running process");
            ERRNO_ESRCH
        }
    }
}

/// `brk(2)`: read or change the break of the user program.
///
/// This is the raw system call. The wrapper of the upstream test library
/// hands the result of the call on unchanged, so the raw call reports the
/// break itself. A request of zero returns the current
/// break, a larger request moves the break up and a smaller one moves it down.
/// A request that cannot be served keeps the old break and reports it, so the
/// caller can see that nothing changed.
///
/// The break is a byte address, while the heap is mapped page by page. A
/// break inside a page keeps that page mapped.
fn brk(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let requested = request.args[0];
    let Some(current) = user.break_address() else {
        // A program without a heap has no break to report. The call stays
        // silent: the console belongs to the user program, and a message from
        // the kernel would end up in the output that is judged.
        return ERRNO_EFAULT;
    };
    if requested == 0 {
        // The query form of the call: it reports the break and changes
        // nothing.
        return current as i64;
    }
    let change = user.set_break(requested);
    // A change of the mapping needs the translation cache to be invalidated
    // before the retired frames are released. That holds for the successful
    // change and for the rolled back attempt as well, because the attempt
    // mapped pages and took them out again.
    let need_flush = user.retired_frames() > 0
        || user.take_tlb_dirty()
        || user.uses_shadow_tables()
        || matches!(change, Ok(HeapChange::RolledBack { .. }) | Err(_));
    if need_flush {
        #[cfg(any(feature = "user-elf", feature = "disk-elf"))]
        crate::process::invalidate_express_user_pages_global();
        crate::arch::paging::flush_asid(user.asid());
        // SAFETY: the cache was just invalidated for this address space's ASID
        // (or globally when asid == 0), so no stale entry can reach a retired
        // frame. One CPU runs the kernel with interrupts disabled.
        unsafe { user.release_retired() };
    }
    match change {
        Ok(HeapChange::Changed { break_address }) => break_address as i64,
        Ok(HeapChange::Unchanged { break_address }) => break_address as i64,
        // The old break and the old content are untouched.
        Ok(HeapChange::Refused { break_address, .. }) => break_address as i64,
        Ok(HeapChange::RolledBack { break_address, .. }) => break_address as i64,
        Err(error) => {
            crate::println!("Gensokyo: brk failed inside the kernel: {:?}", error);
            user.break_address().unwrap_or(current) as i64
        }
    }
}
/// Read CLOCK_REALTIME in the Linux LP64 timeval and optional timezone layouts.
fn gettimeofday(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let tv = request.args[0];
    let tz = request.args[1];
    let (seconds, nanoseconds) = match crate::wall_clock::now() {
        Ok(time) => time,
        Err(error) => return clock_error(error),
    };
    let microseconds = nanoseconds / 1_000;
    if tv != 0 {
        // The structure holds two 64 bit values, so it has no padding that
        // could leak.
        let mut structure = [0u8; gensokyo::time::TIMEVAL_SIZE];
        structure[..8].copy_from_slice(&seconds.to_le_bytes());
        structure[8..].copy_from_slice(&microseconds.to_le_bytes());
        let ok = match user.try_with_private_write_slice(tv, structure.len(), |dst| {
            dst.copy_from_slice(&structure);
        }) {
            Ok(Some(())) => true,
            Ok(None) => {
                user.check_writable(tv, structure.len()).is_ok()
                    && user.copy_to_user(tv, &structure).is_ok()
            }
            Err(_) => false,
        };
        if !ok {
            return ERRNO_EFAULT;
        }
    }
    if tz != 0 {
        // The kernel has no time zone, so the two fields of the structure are
        // zero.
        let timezone = [0u8; gensokyo::time::TIMEZONE_SIZE];
        if user
            .check_writable(tz, gensokyo::time::TIMEZONE_SIZE)
            .is_err()
        {
            return ERRNO_EFAULT;
        }
        if user.copy_to_user(tz, &timezone).is_err() {
            return ERRNO_EFAULT;
        }
    }
    0
}

/// `nanosleep(2)` on the standalone architecture probes, without a Family.
///
/// The request is the `timespec` structure of the raw call: the seconds and
/// the nanoseconds that belong to the second. The structure is read from the
/// user program with one bounded copy that walks the pages of the range, so
/// a request that lies inside the readable user memory is read as it stands,
/// also when it spans two pages. Only a range that is not readable as a
/// whole — because it points into the kernel or because a part of it is not
/// mapped — is refused before a single field is interpreted.
///
/// A duration that is negative, or whose nanoseconds are not below a
/// billion, does not describe a length of time and is refused.
///
/// The wait ends when the counter of the machine reaches the deadline of the
/// duration. The deadline is rounded up, so the wait never ends before the
/// requested duration is over. The kernel measures the duration with the
/// counter of the machine and not with a loop of the program, so the wait
/// takes the requested time whatever the program does.
///
/// The standalone sleep does not write remaining time. The trap/scheduler
/// stops the program when a supervisor budget or default fatal alarm ends
/// this wait; caught signal restart is not implemented.
fn nanosleep(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let duration = match read_sleep_time(request.args[0], user) {
        Ok(duration) => duration,
        Err(error) => return error,
    };
    let deadline = match crate::arch::time::CLOCK.deadline(&duration) {
        Ok(deadline) => deadline,
        Err(error) => return sleep_error(error),
    };
    if !crate::arch::time::wait_until(deadline) {
        // The trap/scheduler boundary handles the supervisor budget or a
        // default terminating alarm after the user-space borrow ends.
        return -4; // Linux EINTR.
    }
    0
}

fn read_sleep_time(
    address: usize,
    user: &UserAddressSpace<'_, '_>,
) -> Result<gensokyo::time::Timespec, i64> {
    let mut structure = [0u8; gensokyo::time::TIMESPEC_SIZE];
    user.copy_from_user(address, &mut structure)
        .map_err(|_| ERRNO_EFAULT)?;
    let seconds = i64::from_le_bytes(structure[..8].try_into().unwrap());
    let nanoseconds = i64::from_le_bytes(structure[8..].try_into().unwrap());
    gensokyo::time::Timespec::new(seconds, nanoseconds).map_err(sleep_error)
}

fn sleep_error(error: gensokyo::time::SleepError) -> i64 {
    use gensokyo::time::SleepError;
    match error {
        SleepError::NoTimebase => ERRNO_ENOSYS,
        SleepError::Invalid => ERRNO_EINVAL,
        SleepError::Overflow => ERRNO_EOVERFLOW,
    }
}

#[derive(Clone, Copy)]
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub struct ClockSleep {
    pub deadline: u64,
    remaining: usize,
    requested: gensokyo::time::Timespec,
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
impl ClockSleep {
    fn relative(requested: gensokyo::time::Timespec, remaining: usize) -> Result<Self, i64> {
        let deadline = crate::arch::time::CLOCK
            .deadline(&requested)
            .map_err(sleep_error)?;
        Ok(Self {
            deadline,
            remaining,
            requested,
        })
    }

    /// Write the outstanding duration into the current task's address space.
    /// A null destination or an absolute sleep carries no remainder buffer.
    pub fn write_remaining(self, now: u64, user: &mut UserAddressSpace<'_, '_>) -> Result<(), i64> {
        if self.remaining == 0 {
            return Ok(());
        }
        let clock = crate::arch::time::CLOCK
            .timebase()
            .expect("live timeout timebase");
        let nanos = (u128::from(self.deadline.saturating_sub(now)) * 1_000_000_000)
            .div_ceil(u128::from(clock.frequency()))
            .min(self.requested.total_nanoseconds());
        let mut bytes = [0; gensokyo::time::TIMESPEC_SIZE];
        bytes[..8].copy_from_slice(&((nanos / 1_000_000_000) as i64).to_le_bytes());
        bytes[8..].copy_from_slice(&((nanos % 1_000_000_000) as i64).to_le_bytes());
        user.copy_to_user(self.remaining, &bytes)
            .map_err(|_| ERRNO_EFAULT)
    }

    /// A caught signal ends the call even if the relative remainder copy
    /// fails. An absolute sleep never touches the optional pointer.
    pub fn interrupt(self, now: u64, user: &mut UserAddressSpace<'_, '_>) -> i64 {
        self.write_remaining(now, user)
            .map_or_else(|error| error, |()| -4)
    }
}

/// Capture the optional relative signal wait timeout without writing it back.
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn signal_wait_deadline(
    address: usize,
    user: &UserAddressSpace<'_, '_>,
) -> Result<Option<u64>, i64> {
    if address == 0 {
        return Ok(None);
    }
    let time = read_sleep_time(address, user)?;
    if time.total_nanoseconds() == 0 {
        return Ok(Some(crate::arch::time::ticks()));
    }
    match crate::arch::time::CLOCK.deadline(&time) {
        Ok(deadline) => Ok(Some(deadline)),
        Err(gensokyo::time::SleepError::Overflow) => Ok(Some(u64::MAX)),
        Err(error) => Err(sleep_error(error)),
    }
}

/// Native pselect6/ppoll read an optional relative timeout once. Their raw
/// syscalls can update it in place, independently of the libc wrappers.
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn readiness_timeout(
    address: usize,
    user: &UserAddressSpace<'_, '_>,
) -> Result<Option<ClockSleep>, i64> {
    if address == 0 {
        return Ok(None);
    }
    let time = read_sleep_time(address, user)?;
    let write_back = if time.total_nanoseconds() == 0 {
        0
    } else {
        address
    };
    ClockSleep::relative(time, write_back).map(Some)
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn readiness_timeout_ms(timeout_ms: i32) -> Result<Option<ClockSleep>, i64> {
    if timeout_ms < 0 {
        return Ok(None);
    }
    let ms = i64::from(timeout_ms);
    let time = gensokyo::time::Timespec::new(ms / 1000, (ms % 1000) * 1_000_000)
        .map_err(|_| ERRNO_EINVAL)?;
    ClockSleep::relative(time, 0).map(Some)
}

/// Copy the request on the inactive kernel root and construct a sleep.
/// Linux v6.12 hrtimer-backed clocks select absolute time with flag bit 0.
/// Absolute realtime requests use the RTC epoch when available.
/// Successful sleeps leave rem untouched; absolute sleeps discard the pointer.
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn sleep_request(
    request: ThreadRequest,
    user: &UserAddressSpace<'_, '_>,
) -> Result<ClockSleep, i64> {
    const TIMER_ABSTIME: u32 = 1;
    let args = request.args;
    let (address, remaining, absolute) = if request.number == SYS_NANOSLEEP {
        (args[0], args[1], false)
    } else {
        match args[0] as i32 {
            0 | 1 | 7 => {}
            2..=6 | 8..=9 | 11 => return Err(-95), // Other known clocks are unsupported.
            _ => return Err(ERRNO_EINVAL),
        }
        (args[2], args[3], args[1] as u32 & TIMER_ABSTIME != 0)
    };
    let time = read_sleep_time(address, user)?;
    if !absolute {
        return ClockSleep::relative(time, remaining);
    }
    let deadline = absolute_deadline(&time, args[0] as i32 == 0)?;
    Ok(ClockSleep {
        deadline,
        remaining: 0,
        requested: time,
    })
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn absolute_deadline(time: &gensokyo::time::Timespec, realtime: bool) -> Result<u64, i64> {
    let clock = crate::arch::time::CLOCK.timebase().map_err(clock_error)?;
    let result = if realtime {
        crate::wall_clock::absolute_deadline(clock, time)
    } else {
        clock.absolute_deadline(time)
    };
    result.map_err(sleep_error)
}

/// Optional LP64 futex timeout. Parse it even if the current word mismatches.
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn futex_deadline(
    address: usize,
    mode: gensokyo::futex::WaitTimeout,
    user: &UserAddressSpace<'_, '_>,
) -> Result<Option<u64>, i64> {
    use gensokyo::futex::WaitTimeout;

    if address == 0 {
        return Ok(None);
    }
    let time = read_sleep_time(address, user)?;
    let deadline = match mode {
        WaitTimeout::Relative => ClockSleep::relative(time, 0)?.deadline,
        WaitTimeout::Monotonic => absolute_deadline(&time, false)?,
        WaitTimeout::Realtime => absolute_deadline(&time, true)?,
    };
    Ok(Some(deadline))
}

/// `uname(2)`: fill the system information structure of the user program.
///
/// The structure is the generic Linux layout of six fields of 65 bytes. The
/// whole range is checked before a single byte is written, so a rejected
/// pointer leaves no partly filled structure behind. The values are the
/// identity of this kernel: the machine field names the architecture that the
/// kernel really runs on, and the other fields carry the name of the project
/// instead of borrowed information about the host.
fn uname(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let address = request.args[0];
    let mut structure = gensokyo::uname::Utsname::empty();
    // The values are short enough for their fields, so this cannot fail. If it
    // ever does, the call reports an error instead of writing a truncated
    // field.
    let (nodename_buf, nodename_len) = current_nodename();
    let (domainname_buf, domainname_len) = current_domainname();
    let filled = structure
        .set(gensokyo::uname::SYSNAME, SYSNAME)
        .and_then(|()| {
            structure.set_bytes(gensokyo::uname::NODENAME, &nodename_buf[..nodename_len])
        })
        .and_then(|()| structure.set(gensokyo::uname::RELEASE, RELEASE))
        .and_then(|()| structure.set(gensokyo::uname::VERSION, VERSION))
        .and_then(|()| structure.set(gensokyo::uname::MACHINE, crate::arch::NAME))
        .and_then(|()| {
            structure.set_bytes(
                gensokyo::uname::DOMAINNAME,
                &domainname_buf[..domainname_len],
            )
        });
    if filled.is_err() {
        crate::println!("Gensokyo: uname could not build the system information");
        return ERRNO_EFAULT;
    }
    // The whole structure is validated before it is written, so the copy
    // cannot fail after it has written the first bytes.
    if user
        .check_writable(address, gensokyo::uname::STRUCTURE_SIZE)
        .is_err()
    {
        return ERRNO_EFAULT;
    }
    if user.copy_to_user(address, structure.as_bytes()).is_err() {
        return ERRNO_EFAULT;
    }
    0
}

pub(crate) fn clock_error(error: gensokyo::time::ClockError) -> i64 {
    match error {
        gensokyo::time::ClockError::NoTimebase => ERRNO_ENOSYS,
        gensokyo::time::ClockError::Overflow => ERRNO_EOVERFLOW,
        gensokyo::time::ClockError::CounterWentBackwards => ERRNO_EIO,
    }
}

/// Read the selected clock or its resolution. Realtime and monotonic,
/// including their coarse aliases, advance on the same hardware counter.
fn clock_query(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let clock_id = request.args[0] as u32 as i32;
    if !matches!(clock_id, 0..=9) {
        return ERRNO_EINVAL;
    }
    let tp = request.args[1];
    let result = if request.number == SYS_CLOCK_GETRES {
        crate::arch::time::CLOCK
            .timebase()
            .map(|clock| clock.resolution_timespec())
    } else if matches!(clock_id, 0 | 5 | 8) {
        crate::wall_clock::now()
    } else {
        crate::arch::time::CLOCK.now_timespec_signed()
    };
    let (seconds, nanoseconds) = match result {
        Ok(time) => time,
        Err(error) => return clock_error(error),
    };
    if request.number == SYS_CLOCK_GETRES && tp == 0 {
        return 0;
    }
    let mut structure = [0u8; gensokyo::time::TIMESPEC_SIZE];
    structure[..8].copy_from_slice(&seconds.to_le_bytes());
    structure[8..].copy_from_slice(&nanoseconds.to_le_bytes());
    let ok = match user.try_with_private_write_slice(tp, structure.len(), |dst| {
        dst.copy_from_slice(&structure);
    }) {
        Ok(Some(())) => true,
        Ok(None) => {
            user.check_writable(tp, structure.len()).is_ok()
                && user.copy_to_user(tp, &structure).is_ok()
        }
        Err(_) => false,
    };
    if !ok {
        return ERRNO_EFAULT;
    }
    0
}

/// `write(2)` for the console descriptors.
///
/// This low-level backend accepts normalized console descriptors 1 and 2,
/// both connected to the same UART. Production callers resolve their real
/// table entries first; only standalone user probes use these numbers alone.
fn write(request: &SyscallRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let descriptor = request.args[0];
    let buffer = request.args[1];
    let length = request.args[2];
    if descriptor != 1 && descriptor != 2 {
        return ERRNO_EBADF;
    }
    if length == 0 {
        // A zero length write transfers nothing and touches no user memory.
        return 0;
    }
    // Validate the whole range before emitting anything, so an invalid
    // pointer cannot leave partial output on the console.
    if user.check_readable(buffer, length).is_err() {
        return ERRNO_EFAULT;
    }
    let mut staging = [0u8; STAGING_BYTES];
    let mut written = 0usize;
    while written < length {
        #[cfg(feature = "disk-suite")]
        if crate::arch::watchdog::expired().is_some() {
            return -4; // Internal budget interruption; caller exits at its event boundary.
        }
        let chunk = STAGING_BYTES.min(length - written);
        if user
            .copy_from_user(buffer + written, &mut staging[..chunk])
            .is_err()
        {
            return ERRNO_EFAULT;
        }
        for byte in &staging[..chunk] {
            crate::arch::put_byte(*byte);
        }
        written += chunk;
    }
    written as i64
}

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
use core::sync::atomic::{AtomicI32, AtomicI64};

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_OFFSET: AtomicI64 = AtomicI64::new(0);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_FREQ: AtomicI64 = AtomicI64::new(0);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_MAXERROR: AtomicI64 = AtomicI64::new(500_000);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_ESTERROR: AtomicI64 = AtomicI64::new(500_000);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_STATUS: AtomicI32 = AtomicI32::new(0);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_CONSTANT: AtomicI64 = AtomicI64::new(2);
#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
static TIMEX_TICK: AtomicI64 = AtomicI64::new(10_000);

#[cfg(any(feature = "user-elf", feature = "disk-elf"))]
pub fn adjtimex_call(
    buf_ptr: usize,
    has_cap_sys_time: bool,
    user: &mut UserAddressSpace<'_, '_>,
) -> i64 {
    if buf_ptr == 0 {
        return ERRNO_EFAULT;
    }
    let mut tx = [0u8; 208];
    if user.copy_from_user(buf_ptr, &mut tx).is_err() {
        return ERRNO_EFAULT;
    }
    let modes = u32::from_le_bytes(tx[0..4].try_into().unwrap());
    const ADJ_OFFSET: u32 = 0x0001;
    const ADJ_FREQUENCY: u32 = 0x0002;
    const ADJ_MAXERROR: u32 = 0x0004;
    const ADJ_ESTERROR: u32 = 0x0008;
    const ADJ_STATUS: u32 = 0x0010;
    const ADJ_TIMECONST: u32 = 0x0020;
    const ADJ_SETOFFSET: u32 = 0x0100;
    const ADJ_NANO: u32 = 0x2000;
    const ADJ_TICK: u32 = 0x4000;
    const ADJ_OFFSET_SINGLESHOT: u32 = 0x8001;
    const ADJ_OFFSET_SS_READ: u32 = 0xa001;
    if modes != 0 && modes != ADJ_OFFSET_SS_READ && !has_cap_sys_time {
        return -1;
    }
    if modes == 0x8000 {
        return ERRNO_EINVAL;
    }
    if modes != 0
        && modes != ADJ_OFFSET_SINGLESHOT
        && modes != ADJ_OFFSET_SS_READ
        && (modes & !0x7fff != 0)
    {
        return ERRNO_EINVAL;
    }
    let offset = i64::from_le_bytes(tx[8..16].try_into().unwrap());
    let freq = i64::from_le_bytes(tx[16..24].try_into().unwrap());
    let maxerror = i64::from_le_bytes(tx[24..32].try_into().unwrap());
    let esterror = i64::from_le_bytes(tx[32..40].try_into().unwrap());
    let status = i32::from_le_bytes(tx[40..44].try_into().unwrap());
    let constant = i64::from_le_bytes(tx[48..56].try_into().unwrap());
    let tick = i64::from_le_bytes(tx[88..96].try_into().unwrap());

    if modes & ADJ_TICK != 0 && !(9000..=11000).contains(&tick) {
        return ERRNO_EINVAL;
    }
    if modes & ADJ_SETOFFSET != 0 {
        let tv_usec = i64::from_le_bytes(tx[80..88].try_into().unwrap());
        let limit = if modes & ADJ_NANO != 0 {
            1_000_000_000
        } else {
            1_000_000
        };
        if !(0..limit).contains(&tv_usec) {
            return ERRNO_EINVAL;
        }
    }
    if modes & ADJ_OFFSET != 0 && modes != ADJ_OFFSET_SINGLESHOT && modes != ADJ_OFFSET_SS_READ {
        let bound = if modes & ADJ_NANO != 0 {
            500_000_000
        } else {
            500_000
        };
        if offset.abs() > bound {
            return ERRNO_EINVAL;
        }
    }
    if modes & ADJ_OFFSET != 0 && modes != ADJ_OFFSET_SINGLESHOT && modes != ADJ_OFFSET_SS_READ {
        TIMEX_OFFSET.store(offset, Ordering::Relaxed);
    }
    if modes & ADJ_FREQUENCY != 0 {
        // Linux clamps freq to [-32768000, 32768000] (500 ppm * 65536).
        TIMEX_FREQ.store(freq.clamp(-32_768_000, 32_768_000), Ordering::Relaxed);
    }
    if modes & ADJ_MAXERROR != 0 {
        TIMEX_MAXERROR.store(maxerror, Ordering::Relaxed);
    }
    if modes & ADJ_ESTERROR != 0 {
        TIMEX_ESTERROR.store(esterror, Ordering::Relaxed);
    }
    if modes & ADJ_STATUS != 0 {
        TIMEX_STATUS.store(status, Ordering::Relaxed);
    }
    if modes & ADJ_TIMECONST != 0 {
        TIMEX_CONSTANT.store(constant.clamp(0, 10), Ordering::Relaxed);
    }
    if modes & ADJ_TICK != 0 {
        TIMEX_TICK.store(tick, Ordering::Relaxed);
    }
    // Populate standard read-back fields at exact 64-bit struct __kernel_timex offsets.
    tx[8..16].copy_from_slice(&TIMEX_OFFSET.load(Ordering::Relaxed).to_le_bytes());
    tx[16..24].copy_from_slice(&TIMEX_FREQ.load(Ordering::Relaxed).to_le_bytes());
    tx[24..32].copy_from_slice(&TIMEX_MAXERROR.load(Ordering::Relaxed).to_le_bytes());
    tx[32..40].copy_from_slice(&TIMEX_ESTERROR.load(Ordering::Relaxed).to_le_bytes());
    tx[40..44].copy_from_slice(&TIMEX_STATUS.load(Ordering::Relaxed).to_le_bytes());
    tx[48..56].copy_from_slice(&TIMEX_CONSTANT.load(Ordering::Relaxed).to_le_bytes());
    tx[56..64].copy_from_slice(&1i64.to_le_bytes()); // precision
    tx[64..72].copy_from_slice(&32_768_000i64.to_le_bytes()); // tolerance
    if let Ok((sec, nsec)) = crate::wall_clock::now() {
        tx[72..80].copy_from_slice(&sec.to_le_bytes());
        tx[80..88].copy_from_slice(&(nsec / 1000).to_le_bytes());
    }
    tx[88..96].copy_from_slice(&TIMEX_TICK.load(Ordering::Relaxed).to_le_bytes());
    if user.check_writable(buf_ptr, tx.len()).is_err() || user.copy_to_user(buf_ptr, &tx).is_err() {
        return ERRNO_EFAULT;
    }
    0 // TIME_OK
}

/// Standalone user probes have only their original console descriptors.
/// Production families resolve real descriptors before invoking this UART
/// backend. This fallback never fabricates a filesystem or successful open.
pub fn standalone_file(request: FileRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    if request.number == SYS_WRITEV {
        return writev(request, user);
    }
    if request.number == SYS_WRITE {
        write(
            &SyscallRequest {
                number: SYS_WRITE,
                args: [request.args[0], request.args[1], request.args[2], 0, 0, 0],
            },
            user,
        )
    } else {
        record_unsupported(request.number);
        ERRNO_ENOSYS
    }
}

/// The iovec table is frozen with its address space on the sole hart. Copy
/// every descriptor before output validation, then re-read the same immutable
/// table while writing. No user reference or descriptor borrow crosses U.
/// Completed vectors survive a later data-buffer fault as a short write.
fn writev(request: FileRequest, user: &mut UserAddressSpace<'_, '_>) -> i64 {
    let fd = request.args[0];
    if fd != 1 && fd != 2 {
        return ERRNO_EBADF;
    }
    let count = request.args[2];
    if count > 1024 {
        return ERRNO_EINVAL;
    }
    if count == 0 {
        return 0;
    }
    let table = request.args[1];
    if user.check_readable(table, count * 16).is_err() {
        return ERRNO_EFAULT;
    }
    let mut record = [0u8; 16];
    for index in 0..count {
        if user
            .copy_from_user(table + index * 16, &mut record)
            .is_err()
        {
            return ERRNO_EFAULT;
        }
        let length = u64::from_le_bytes(record[8..].try_into().expect("iovec length"));
        if length > isize::MAX as u64 {
            return ERRNO_EINVAL;
        }
    }
    let mut written = 0usize;
    let cap = (i32::MAX as usize) & !4095;
    for index in 0..count {
        if written == cap {
            break;
        }
        if user
            .copy_from_user(table + index * 16, &mut record)
            .is_err()
        {
            return if written == 0 {
                ERRNO_EFAULT
            } else {
                written as i64
            };
        }
        let address = u64::from_le_bytes(record[..8].try_into().expect("iovec address")) as usize;
        let length = (u64::from_le_bytes(record[8..].try_into().expect("iovec length")) as usize)
            .min(cap - written);
        let result = write(
            &SyscallRequest {
                number: SYS_WRITE,
                args: [fd, address, length, 0, 0, 0],
            },
            user,
        );
        if result < 0 {
            return if written == 0 { result } else { written as i64 };
        }
        written += result as usize;
        if result as usize != length {
            break;
        }
    }
    written as i64
}
