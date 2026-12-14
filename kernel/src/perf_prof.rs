//! Lightweight in-kernel syscall and event tick profiler.
//!
//! Enabled only with `--features perf-profile`; compiles to empty inline stubs
//! in production (`contest`) builds so there is zero runtime or BSS overhead.
//!
//! SAFETY model: single-hart kernel with interrupts disabled inside kernel
//! mode; all counters live in a static `UnsafeCell` accessed exclusively by
//! kernel code on the sole hart.

#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum EventKind {
    File = 0,
    Memory = 1,
    PageFaultCow = 2,
    PageFaultDemand = 3,
    PageFaultStack = 4,
    PageFaultOther = 5,
    Fork = 6,
    Wait = 7,
    Process = 8,
    Thread = 9,
    Signal = 10,
    Yielded = 11,
}

/// Successful bytes on the connected socket_send path and the disposition
/// of queued COW payloads. Peeks and failed copies do not consume payload.
#[cfg(feature = "perf-profile")]
#[derive(Clone, Copy)]
pub enum StreamBytes {
    Borrowed,
    Copied,
    Installed,
    Fallback,
    Materialized,
}

#[cfg(feature = "perf-profile")]
mod inner {
    use super::EventKind;
    use core::cell::UnsafeCell;

    const MAX_SYSCALL: usize = 512;
    const NUM_EVENTS: usize = 12;

    const EVENT_NAMES: [&str; NUM_EVENTS] = [
        "File",
        "Memory",
        "PF_Cow",
        "PF_Demand",
        "PF_Stack",
        "PF_Other",
        "Fork",
        "Wait",
        "Process",
        "Thread",
        "Signal",
        "Yielded",
    ];

    struct Counters {
        stream: [u64; 5],
        start_ticks: u64,
        slice_ticks: u64,
        slice_calls: u64,
        sched_ticks: u64,
        sched_loops: u64,
        fast_calls: [u64; MAX_SYSCALL],
        fast_ticks: [u64; MAX_SYSCALL],
        slow_calls: [u64; MAX_SYSCALL],
        slow_ticks: [u64; MAX_SYSCALL],
        event_calls: [u64; NUM_EVENTS],
        event_ticks: [u64; NUM_EVENTS],
    }

    impl Counters {
        const fn new() -> Self {
            Self {
                stream: [0; 5],
                start_ticks: 0,
                slice_ticks: 0,
                slice_calls: 0,
                sched_ticks: 0,
                sched_loops: 0,
                fast_calls: [0; MAX_SYSCALL],
                fast_ticks: [0; MAX_SYSCALL],
                slow_calls: [0; MAX_SYSCALL],
                slow_ticks: [0; MAX_SYSCALL],
                event_calls: [0; NUM_EVENTS],
                event_ticks: [0; NUM_EVENTS],
            }
        }
    }

    struct Cell(UnsafeCell<Counters>);
    // SAFETY: sole hart kernel; no concurrent access.
    unsafe impl Sync for Cell {}

    static PROF: Cell = Cell(UnsafeCell::new(Counters::new()));

    #[inline(always)]
    pub fn now() -> u64 {
        crate::arch::time::ticks()
    }

    pub fn record_stream(kind: super::StreamBytes, bytes: usize) {
        // SAFETY: interrupts are disabled on the sole hart. This borrow ends
        // before returning to socket code. No calls into reset/dump occur here.
        let slot = unsafe { &mut (*PROF.0.get()).stream[kind as usize] };
        *slot = slot.saturating_add(bytes as u64);
    }

    pub fn reset() {
        // SAFETY: sole hart, interrupts disabled.
        unsafe {
            let c = &mut *PROF.0.get();
            *c = Counters::new();
            c.start_ticks = now();
        }
    }

    #[inline(always)]
    pub fn record_fast_syscall(nr: usize, ticks: u64) {
        if nr < MAX_SYSCALL {
            // SAFETY: sole hart, interrupts disabled.
            unsafe {
                let c = &mut *PROF.0.get();
                c.fast_calls[nr] += 1;
                c.fast_ticks[nr] += ticks;
            }
        }
    }

    #[inline(always)]
    pub fn record_slow_syscall(nr: usize, ticks: u64) {
        if nr < MAX_SYSCALL {
            // SAFETY: sole hart, interrupts disabled.
            unsafe {
                let c = &mut *PROF.0.get();
                c.slow_calls[nr] += 1;
                c.slow_ticks[nr] += ticks;
            }
        }
    }

    #[inline(always)]
    pub fn record_event(kind: EventKind, ticks: u64) {
        // SAFETY: sole hart, interrupts disabled.
        unsafe {
            let c = &mut *PROF.0.get();
            let idx = kind as usize;
            c.event_calls[idx] += 1;
            c.event_ticks[idx] += ticks;
        }
    }

    #[inline(always)]
    pub fn record_slice(ticks: u64) {
        // SAFETY: sole hart, interrupts disabled.
        unsafe {
            let c = &mut *PROF.0.get();
            c.slice_calls += 1;
            c.slice_ticks += ticks;
        }
    }

    #[inline(always)]
    pub fn record_sched(ticks: u64) {
        // SAFETY: sole hart, interrupts disabled.
        unsafe {
            let c = &mut *PROF.0.get();
            c.sched_loops += 1;
            c.sched_ticks += ticks;
        }
    }

    fn syscall_name(nr: usize) -> &'static str {
        match nr {
            17 => "getcwd",
            23 => "dup",
            24 => "dup3",
            25 => "fcntl",
            29 => "ioctl",
            34 => "mkdirat",
            35 => "unlinkat",
            46 => "ftruncate",
            48 => "faccessat",
            49 => "chdir",
            56 => "openat",
            57 => "close",
            59 => "pipe2",
            61 => "getdents64",
            62 => "lseek",
            63 => "read",
            64 => "write",
            65 => "readv",
            66 => "writev",
            67 => "pread64",
            68 => "pwrite64",
            69 => "preadv",
            70 => "pwritev",
            71 => "sendfile",
            72 => "pselect6",
            73 => "ppoll",
            78 => "readlinkat",
            79 => "newfstatat",
            80 => "fstat",
            82 => "fsync",
            93 => "exit",
            94 => "exit_group",
            96 => "set_tid_addr",
            98 => "futex",
            101 => "nanosleep",
            113 => "clock_gettime",
            115 => "clock_nanosleep",
            124 => "sched_yield",
            129 => "kill",
            130 => "tkill",
            131 => "tgkill",
            134 => "rt_sigaction",
            135 => "rt_sigprocmask",
            139 => "rt_sigreturn",
            160 => "uname",
            169 => "gettimeofday",
            172 => "getpid",
            173 => "getppid",
            174 => "getuid",
            175 => "geteuid",
            178 => "gettid",
            198 => "socket",
            200 => "bind",
            201 => "listen",
            202 => "accept",
            203 => "connect",
            206 => "sendto",
            207 => "recvfrom",
            208 => "setsockopt",
            209 => "getsockopt",
            214 => "brk",
            215 => "munmap",
            216 => "mremap",
            220 => "clone",
            221 => "execve",
            222 => "mmap",
            226 => "mprotect",
            233 => "madvise",
            260 => "wait4",
            261 => "prlimit64",
            278 => "getrandom",
            291 => "statx",
            435 => "clone3",
            _ => "other",
        }
    }

    pub fn dump(label: &str) {
        let end = now();
        let freq = crate::arch::time::CLOCK
            .timebase()
            .map(|tb| tb.frequency())
            .unwrap_or(10_000_000)
            .max(1);
        // SAFETY: sole hart, interrupts disabled.
        let c = unsafe { &*PROF.0.get() };
        let wall = end.saturating_sub(c.start_ticks).max(1);
        let fast_total: u64 = c.fast_ticks.iter().sum();
        let fast_calls_total: u64 = c.fast_calls.iter().sum();
        let event_total: u64 = c.event_ticks.iter().sum();
        let event_calls_total: u64 = c.event_calls.iter().sum();
        let user_est = c.slice_ticks.saturating_sub(fast_total);

        let to_ms = |t: u64| t.saturating_mul(1000) / freq;
        let to_pct10 = |t: u64| t.saturating_mul(1000) / wall;
        let to_us10 = |t: u64, n: u64| {
            if n == 0 {
                0
            } else {
                t.saturating_mul(10_000_000) / (freq.saturating_mul(n).max(1))
            }
        };

        crate::println!(
            "Gensokyo: PERF_PROFILE_BEGIN {} wall={}ms freq={}Hz",
            label,
            to_ms(wall),
            freq
        );
        crate::println!(
            "  breakdown: user={}ms({}.{}%) fast_sys={}ms({}.{}%,n={}) slow_evt={}ms({}.{}%,n={}) sched={}ms({}.{}%,n={}) slices={}",
            to_ms(user_est),
            to_pct10(user_est) / 10,
            to_pct10(user_est) % 10,
            to_ms(fast_total),
            to_pct10(fast_total) / 10,
            to_pct10(fast_total) % 10,
            fast_calls_total,
            to_ms(event_total),
            to_pct10(event_total) / 10,
            to_pct10(event_total) % 10,
            event_calls_total,
            to_ms(c.sched_ticks),
            to_pct10(c.sched_ticks) / 10,
            to_pct10(c.sched_ticks) % 10,
            c.sched_loops,
            c.slice_calls,
        );
        for (i, name) in EVENT_NAMES.iter().enumerate() {
            if c.event_calls[i] > 0 {
                let t = c.event_ticks[i];
                let avg10 = to_us10(t, c.event_calls[i]);
                crate::println!(
                    "  event {:<10} {:>6}ms ({:>2}.{}%) calls={:<8} avg={}.{}us",
                    name,
                    to_ms(t),
                    to_pct10(t) / 10,
                    to_pct10(t) % 10,
                    c.event_calls[i],
                    avg10 / 10,
                    avg10 % 10,
                );
            }
        }
        // Top 15 syscalls by total (fast + slow) ticks.
        let mut top: [(usize, u64); 15] = [(0, 0); 15];
        for nr in 0..MAX_SYSCALL {
            let tot = c.fast_ticks[nr] + c.slow_ticks[nr];
            if tot == 0 {
                continue;
            }
            if tot > top[14].1 {
                top[14] = (nr, tot);
                let mut k = 14;
                while k > 0 && top[k].1 > top[k - 1].1 {
                    top.swap(k, k - 1);
                    k -= 1;
                }
            }
        }
        for &(nr, tot) in &top {
            if tot == 0 {
                break;
            }
            let fc = c.fast_calls[nr];
            let sc = c.slow_calls[nr];
            let avg10 = to_us10(tot, fc + sc);
            crate::println!(
                "  sys #{:<3} {:<15} {:>6}ms ({:>2}.{}%) fast={:<8} slow={:<8} avg={}.{}us",
                nr,
                syscall_name(nr),
                to_ms(tot),
                to_pct10(tot) / 10,
                to_pct10(tot) % 10,
                fc,
                sc,
                avg10 / 10,
                avg10 % 10,
            );
        }
        if c.stream != [0; 5] {
            let [borrowed, copied, installed, fallback, materialized] = c.stream;
            crate::println!(
                "  stream bytes: borrowed={} copied={} installed={} fallback={} materialized={}",
                borrowed,
                copied,
                installed,
                fallback,
                materialized
            );
        }
        crate::println!("Gensokyo: PERF_PROFILE_END {}", label);
    }
}

#[cfg(not(feature = "perf-profile"))]
#[allow(dead_code)]
mod inner {
    use super::EventKind;
    #[inline(always)]
    pub fn now() -> u64 {
        0
    }
    #[inline(always)]
    pub fn reset() {}
    #[inline(always)]
    pub fn record_fast_syscall(_nr: usize, _ticks: u64) {}
    #[inline(always)]
    pub fn record_slow_syscall(_nr: usize, _ticks: u64) {}
    #[inline(always)]
    pub fn record_event(_kind: EventKind, _ticks: u64) {}
    #[inline(always)]
    pub fn record_slice(_ticks: u64) {}
    #[inline(always)]
    pub fn record_sched(_ticks: u64) {}
    #[inline(always)]
    pub fn dump(_label: &str) {}
}

#[allow(unused_imports)]
pub use inner::{
    dump, now, record_event, record_fast_syscall, record_sched, record_slice, record_slow_syscall,
    reset,
};

#[cfg(feature = "perf-profile")]
pub use inner::record_stream;
