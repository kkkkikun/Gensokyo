#!/usr/bin/env python3
"""Validate one unmodified default-entry boot serial log against official release disks.

Checks boot/shutdown/accounting, ordered groups, basic execution and optional
upstream checkers, LTP summaries, BusyBox, Lua, Netperf, iperf3, and libc-bench.
"""
from pathlib import Path
import argparse
import hashlib
import json
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from resource_accounting import namespace_heap_verified

EXPECTED_GROUPS = [
    "basic-musl",
    "basic-glibc",
    "ltp-musl",
    "ltp-glibc",
    "busybox-musl",
    "busybox-glibc",
    "lua-musl",
    "lua-glibc",
    "netperf-musl",
    "netperf-glibc",
    "iperf-musl",
    "iperf-glibc",
    "libcbench-musl",
    "libcbench-glibc",
    "libctest-musl",
    "libctest-glibc",
    "iozone-musl",
    "iozone-glibc",
    "unixbench-musl",
    "unixbench-glibc",
    "cyclictest-musl",
    "cyclictest-glibc",
    "lmbench-musl",
    "lmbench-glibc",
]

ADDED_LTP = (
    "lseek01", "preadv01", "pwritev01", "preadv202",
    "brk01", "close01", "dup01", "dup02",
    "dup03", "dup201", "dup202", "exit02",
    "ftruncate01", "futex_wait01", "futex_wait_bitset01", "futex_wake01",
    "getcwd01", "getrandom01", "getrandom02", "getrandom03",
    "getrandom04", "getrusage01", "getrusage02", "gettimeofday01",
    "getuid01", "pread01", "pwrite01", "readv01",
    "readv02", "times01", "umask01", "uname02",
    "writev01", "alarm02", "alarm03", "alarm05",
    "brk02", "chdir04", "chmod01", "chown01",
    "chown02", "chown05", "clock_getres01", "close02",
    "creat01", "creat03", "dup04", "dup06",
    "dup07", "dup203", "dup204", "dup205",
    "dup206", "dup207", "dup3_01", "dup3_02",
    "exit_group01", "fallocate03", "fchmod01", "fchmodat01",
    "fchown01", "fchown02", "fcntl02", "fcntl03",
    "fcntl04", "fcntl08", "fcntl12", "fork01",
    "fork03", "fork04", "fork07", "fork08",
    "fork10", "fstat03", "fstatfs02", "ftruncate03",
    "geteuid01", "getpgid02", "getpgrp01", "getpid02",
    "getppid02", "getrlimit01", "getrlimit02", "getrlimit03",
    "getsid01", "getsid02", "kill03", "kill06",
    "lseek07", "mmap02", "mmap05", "mmap06",
    "mmap15", "nanosleep02", "nanosleep04", "open01",
    "open03", "openat01", "pipe01", "pipe02",
    "pipe03", "pipe06", "pipe08", "pipe10",
    "pipe11", "pipe12", "pread02", "preadv02",
    "pselect03", "pwrite02", "pwritev02", "read01",
    "read04", "rmdir01", "sched_get_priority_max02", "sched_get_priority_min02",
    "select03", "select04", "sendfile02", "sendfile03",
    "sendfile04", "sendfile05", "sendfile06", "setpgid02",
    "shmdt01", "shmdt02", "signal01", "signal02",
    "signal04", "socket02", "socketpair02", "stat02",
    "tgkill01", "tgkill03", "time01", "tkill01",
    "tkill02", "truncate02", "unlink07", "unlinkat01",
    "wait01", "wait02", "wait401", "wait402",
    "waitpid03", "waitpid04", "waitpid06", "waitpid07",
    "waitpid08", "waitpid09", "write01", "write02",
    "write03", "write05", "write06", "writev07",
    "clock_nanosleep01", "clock_nanosleep04", "clone302", "getpeername01",
    "getsockname01", "ppoll01", "sendfile03_64", "sendfile04_64",
    "shmctl08", "gettid02", "sched_getaffinity01", "sched_getparam03",
    "sched_getscheduler01", "ftruncate03_64", "accept4_01", "access01",
    "access03", "alarm06", "alarm07", "chmod03",
    "chmod07", "chown03", "clock_gettime02", "clone01",
    "clone03", "clone06", "clone07", "confstr01",
    "dup05", "epoll_create01", "epoll_create1_01", "epoll_create1_02",
    "epoll_ctl01", "epoll_ctl02", "epoll_ctl03", "epoll_pwait01",
    "epoll_pwait02", "epoll_pwait04", "epoll_pwait05", "epoll_wait01",
    "epoll_wait03", "epoll_wait04", "eventfd2_01", "eventfd2_02",
    "eventfd2_03", "faccessat01", "faccessat02", "faccessat201",
    "faccessat202", "fchdir01", "fchdir02", "fchmod02",
    "fchmod03", "fchmod04", "fchmodat02", "fchown03",
    "fchown05", "fcntl02_64", "fcntl03_64", "fcntl04_64",
    "fcntl05", "fcntl05_64", "fcntl08_64", "fcntl12_64",
    "fcntl15", "fcntl15_64", "fcntl29", "fcntl29_64",
    "fcntl34", "fcntl34_64", "flock01", "flock02",
    "fpathconf01", "fstat02", "fstat02_64", "fstat03_64",
    "fstatfs02_64", "ftruncate01_64", "futex_wait04", "futex_wake03",
    "getdents01", "getdomainname01", "getegid02", "getegid02_16",
    "getgid01", "getgid03", "gethostname01", "getitimer01",
    "getitimer02", "getpagesize01", "getpriority01", "getpriority02",
    "getrandom05", "gettid01", "in6_01", "ioctl_ns07",
    "link02", "link04", "link05", "llseek02",
    "llseek03", "lseek02", "lstat01", "lstat01_64",
    "lstat02", "lstat02_64", "madvise03", "madvise05",
    "madvise10", "membarrier01", "memcmp01", "memcpy01",
    "memset01", "mincore02", "mincore04", "mkdir05",
    "mknod02", "mknod09", "mlock01", "mlock04",
    "mmap19", "mmap20", "mprotect05", "msgctl01",
    "msgctl02", "msgctl03", "msgctl04", "msgctl12",
    "msgget01", "msgget02", "msgrcv01", "msgrcv02",
    "msgrcv06", "msgrcv07", "msgrcv08", "msgsnd01",
    "msgsnd02", "msgsnd06", "munlock01", "nice01",
    "nice02", "nice03", "open06", "open07",
    "open08", "open09", "pathconf01", "pause01",
    "personality01", "pipe13", "pipe14", "posix_fadvise02",
    "posix_fadvise02_64", "posix_fadvise04", "posix_fadvise04_64", "prctl01",
    "prctl08", "pread01_64", "pread02_64", "preadv01_64",
    "preadv02_64", "preadv201_64", "preadv202_64", "pselect02_64",
    "pselect03_64", "pwrite01_64", "pwrite02_64", "pwrite03",
    "pwrite03_64", "pwrite04", "pwrite04_64", "pwritev01_64",
    "pwritev02_64", "pwritev201", "pwritev201_64", "pwritev202",
    "pwritev202_64", "read03", "readdir01", "readlink01",
    "rt_sigsuspend01", "sbrk02", "sched_get_priority_max01", "sched_get_priority_min01",
    "sched_getparam01", "sched_getscheduler02", "sched_rr_get_interval01", "sched_rr_get_interval03",
    "sched_setparam01", "sched_setparam02", "sched_setparam03", "sched_setparam04",
    "semctl02", "semctl03", "semctl04", "semctl05",
    "semctl07", "semget01", "semget02", "semop01",
    "semop02", "semop04", "sendfile02_64", "sendfile05_64",
    "sendfile06_64", "sendfile08", "sendfile08_64", "setdomainname01",
    "setdomainname02", "setdomainname03", "setegid01", "setegid02",
    "setfsgid01", "setfsgid02", "setfsuid01", "setfsuid02",
    "setfsuid03", "setgid01", "setgid02", "setgid03",
    "setgroups01", "setgroups02", "sethostname01", "sethostname02",
    "sethostname03", "setitimer02", "setpgrp02", "setpriority01",
    "setregid01", "setregid02", "setregid03", "setregid04",
    "setresgid02", "setresgid03", "setresuid01", "setresuid02",
    "setresuid03", "setreuid01", "setreuid02", "setreuid03",
    "setreuid04", "setreuid05", "setreuid06", "setrlimit02",
    "setrlimit03", "setrlimit05", "setsockopt03", "setsockopt04",
    "setuid01", "setuid03", "shmat03", "shmat04",
    "shmem_2nstest", "shmnstest", "sigaltstack02", "sigpending02",
    "sigsuspend01", "sigwait01", "stat01", "stat01_64",
    "stat02_64", "stat03", "stat03_64", "statfs02",
    "statfs02_64", "statvfs02", "statx02", "statx03",
    "symlink02", "symlink04", "syscall01", "timerfd02",
    "timerfd_create01", "timerfd_gettime01", "timerfd_settime01", "truncate02_64",
    "uname04", "unlink05", "unlink08", "utime07",
    "utsname01", "utsname02", "wait403", "waitid01",
    "waitid02", "waitid03", "waitid04", "waitid05",
    "waitid06", "waitid09", "waitid11", "waitpid01",
    "waitpid10", "waitpid11", "waitpid12", "waitpid13",
    "abort01", "capget01", "capget02", "capset01",
    "capset03", "capset04", "clock_settime01", "clock_settime02",
    "clock_settime03", "creat04", "execve03", "fcntl30",
    "fcntl30_64", "fcntl37", "fcntl37_64", "fgetxattr03",
    "flistxattr01", "flistxattr02", "flistxattr03", "getegid01",
    "getegid01_16", "getuid03", "getxattr01", "kill11",
    "lgetxattr01", "lgetxattr02", "listxattr01", "listxattr02",
    "listxattr03", "llistxattr01", "llistxattr02", "llistxattr03",
    "memfd_create02", "mkdir04", "mq_timedreceive01", "msgrcv05",
    "msgsnd05", "openat201", "openat203", "pidfd_open01",
    "pidfd_open02", "pidfd_open03", "pidfd_open04", "pipe2_01",
    "pipe2_04", "semop03", "setresuid04", "setresuid05",
    "setreuid07", "settimeofday01", "setuid04", "splice01",
    "splice02", "splice03", "splice04", "syslog12",
    "tee01", "tee02", "timer_delete01", "timer_delete02",
    "timer_getoverrun01", "timer_gettime01", "timer_settime01", "timer_settime02",
    "vmsplice01", "vmsplice02", "vmsplice03", "vmsplice04",
    "accept01", "epoll_wait07", "fcntl13", "fcntl13_64",
    "flock03", "flock06", "getcpu01", "getdents02",
    "getpgid01", "getsockopt01", "inotify_init1_01", "inotify_init1_02",
    "ioprio_get01", "ioprio_set01", "ioprio_set02", "ioprio_set03",
    "kcmp01", "kcmp02", "mknod01", "mq_timedsend01",
    "mq_unlink01", "pidfd_getfd01", "pidfd_getfd02", "prctl05",
    "process_vm01", "process_vm_readv02", "process_vm_readv03", "process_vm_writev02",
    "sched_setaffinity01", "sched_setparam05", "sched_setscheduler01", "sched_setscheduler02",
    "sem_nstest", "setpriority02", "shmat02", "shmctl02",
    "shmctl07", "shmget04", "signal03", "signal05",
    "socket01", "socketpair01", "waitid07", "waitid08",
    "chroot01", "chroot03", "chroot04", "clock_gettime04",
    "clock_nanosleep02", "dirtypipe", "epoll_wait02", "fcntl36",
    "fcntl36_64", "fork_procs", "fsync02", "fsync03",
    "futex_wait05", "futex_wake02", "geteuid02", "inotify11",
    "mesgq_nstest", "name_to_handle_at01", "name_to_handle_at02", "open02",
    "open11", "open_by_handle_at01", "poll02", "prctl09",
    "pselect01", "pselect01_64", "semtest_2ns", "sendfile07",
    "sendfile07_64", "sighold02", "sync_file_range01", "times03",
    "unshare01", "unshare02",
    "accept03", "access02", "creat06", "dirtyc0w",
    "eventfd01", "eventfd02", "eventfd03", "eventfd04",
    "eventfd05", "execl01", "execlp01", "execv01",
    "execvp01", "mkdirat02", "mlock03", "mqns_01",
    "mqns_02", "read02", "readahead01", "readlinkat01",
    "select01", "setpgid03", "setsockopt01", "splice07",
    "utsname04",
    "add_key02", "add_key03", "add_key04", "adjtimex01",
    "adjtimex03", "chdir01", "copy_file_range01", "fallocate04",
    "fanotify01", "fanotify04", "fanotify08", "fgetxattr01",
    "fremovexattr01", "fsconfig01", "fsetxattr01", "fsmount01",
    "fsmount02", "fsopen01", "fsopen02", "fspick01",
    "fspick02", "fstatfs01", "fstatfs01_64", "fsync01",
    "getxattr02", "inotify01", "inotify05", "io_cancel01",
    "io_destroy02", "io_getevents01", "io_setup02", "io_submit02",
    "io_submit03", "ioctl05", "keyctl01", "keyctl03",
    "keyctl04", "keyctl05", "keyctl06", "lremovexattr01",
    "mkdir09", "mmap17", "mount01", "move_mount01",
    "open_tree01", "open_tree02", "posix_fadvise01", "posix_fadvise01_64",
    "posix_fadvise03", "posix_fadvise03_64", "rename01", "rename03",
    "rename04", "rename05", "rename06", "rename07",
    "rename08", "rename10", "rename13", "request_key01",
    "request_key05", "rmdir02", "setxattr01", "splice08",
    "splice09", "statfs01", "statfs01_64", "statfs03",
    "statfs03_64", "statvfs01", "statx01", "thp01",
    "utime01", "utime02", "utime03", "utime04",
    "utime05",
    "access04", "add_key01", "adjtimex02", "bind01",
    "chmod05", "chmod06", "chown04", "clock_adjtime01",
    "clock_adjtime02", "creat08", "creat09", "fanotify14",
    "fanotify20", "fchmod05", "fchmod06", "fchown04",
    "fgetxattr02", "fremovexattr02", "fsconfig02", "getcwd02",
    "inotify04", "link08", "llseek01", "madvise02",
    "mkdir02", "mkdir03", "mlock02", "mlock202",
    "mount07", "move_mount02", "mq_open01", "munlock02",
    "munlockall01", "open10", "pidfd_send_signal02", "prctl03",
    "recvmsg01", "request_key02", "semctl01", "sendmmsg01",
    "sendmmsg02", "settimeofday02", "shmctl01", "shmctl03",
    "shmget02", "shmget03", "truncate03", "truncate03_64",
    "utime06", "utimes01",
    "bind02", "bind03", "clone301", "epoll_ctl04",
    "epoll_ctl05", "execve02", "execve04", "execve05",
    "execveat01", "execveat02", "fchdir03", "keyctl08",
    "madvise01", "mincore03", "open_by_handle_at02", "pipe2_02",
    "prctl02", "rename09", "rename12", "rmdir03",
    "sched_rr_get_interval02", "setrlimit04", "setxattr02",
)

EXTRA_LTP_MUSL = (
    "execle01", "execve01", "execve06", "shmat01",
)

EXTRA_LTP_GLIBC = (
    "clone04", "epoll_create02",
    "fallocate05", "getcontext01", "gethostbyname_r01",
    "gethostid01", "gethostname02", "mallinfo01", "mallinfo02",
    "mallopt01", "nice04",
    "readlink03", "readlinkat02", "sbrk01", "sched_setscheduler04",
    "setgroups03", "sigtimedwait01", "sigwaitinfo01",
    "pathconf02", "recvmmsg01",
)
EXPECTED_LTP = [
    "exit01",
    "fdatasync01",
    "futex_wait02",
    "getpid01",
    "getppid01",
    "poll01",
    "preadv201",
    "pselect02",
    *ADDED_LTP,
]
NETWORK_CASES = {
    "netperf": ["UDP_STREAM", "TCP_STREAM", "UDP_RR", "TCP_RR", "TCP_CRR"],
    "iperf": ["BASIC_UDP", "BASIC_TCP", "PARALLEL_UDP", "PARALLEL_TCP", "REVERSE_UDP", "REVERSE_TCP"],
}
LIBCBENCH_CASES = [
    'b_malloc_sparse (0)',
    'b_malloc_bubble (0)',
    'b_malloc_tiny1 (0)',
    'b_malloc_tiny2 (0)',
    'b_malloc_big1 (0)',
    'b_malloc_big2 (0)',
    'b_malloc_thread_stress (0)',
    'b_malloc_thread_local (0)',
    'b_string_strstr ("abcdefghijklmnopqrstuvwxyz")',
    'b_string_strstr ("azbycxdwevfugthsirjqkplomn")',
    'b_string_strstr ("aaaaaaaaaaaaaacccccccccccc")',
    'b_string_strstr ("aaaaaaaaaaaaaaaaaaaaaaaaac")',
    'b_string_strstr ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac")',
    'b_string_memset (0)',
    'b_string_strchr (0)',
    'b_string_strlen (0)',
    'b_pthread_createjoin_serial1 (0)',
    'b_pthread_createjoin_serial2 (0)',
    'b_pthread_create_serial1 (0)',
    'b_pthread_uselesslock (0)',
    'b_utf8_bigbuf (0)',
    'b_utf8_onebyone (0)',
    'b_stdio_putcgetc (0)',
    'b_stdio_putcgetc_unlocked (0)',
    'b_regex_compile ("(a|b|c)*d*b")',
    'b_regex_search ("(a|b|c)*d*b")',
    'b_regex_search ("a{25}b")',
]
LTP_SUMMARY = re.compile(
    r"Summary:\s*\npassed\s+(\d+)\s*\nfailed\s+(\d+)\s*\nbroken\s+(\d+)\s*\nskipped\s+(\d+)\s*\nwarnings\s+(\d+)"
)


def parse_case_accounts(text: str) -> list[dict]:
    begins = list(re.finditer(r"^Gensokyo: disk suite begin: (.+)$", text, re.M))
    rows = []
    for index, match in enumerate(begins):
        start = match.start()
        end = begins[index + 1].start() if index + 1 < len(begins) else len(text)
        chunk = text[start:end]
        path = match.group(1)
        results = list(re.finditer(
            r"^Gensokyo: disk suite result: " + re.escape(path) + r": (.+)$",
            chunk,
            re.M,
        ))
        accounts = re.findall(
            r"^Gensokyo: disk suite accounting: "
            + re.escape(path)
            + r": frames=(\d+)->(\d+) live=(\d+) heap=(.+)->(.+)$",
            chunk,
            re.M,
        )
        audits = re.findall(
            r"^Gensokyo: user elf: unsupported syscalls count=(\d+) first=(\d+) last=(\d+)$",
            chunk,
            re.M,
        )
        assert len(results) == 1, f"{path}: expected 1 terminal result, got {results}"
        assert len(accounts) == 1, f"{path}: expected 1 accounting line, got {accounts}"
        frames_a, frames_b, live, _, _ = accounts[0]
        assert frames_a == frames_b, f"{path}: frames leaked {frames_a}->{frames_b}"
        assert live == "0", f"{path}: live tasks remaining {live}"
        rows.append(
            {
                "start": start,
                "path": path,
                "result": results[0][1],
                "result_at": start + results[0].start(),
                "frames": int(frames_a),
                "unsupported_calls": list(map(int, audits[0])) if len(audits) == 1 else None,
            }
        )
    return rows


def check_basic_group(
    flavor: str,
    segment: str,
    rows: list[dict],
    checker_dir: Path | None,
    work_dir: Path,
) -> dict:
    root = Path(__file__).resolve().parents[1]
    manifest = json.loads((root / "tests/regression/basic.json").read_text())
    by_path = {row["path"]: row for row in rows}
    expected_paths = [f"/{flavor}/basic/{name}" for name in manifest["cases"]]
    nonzero_results = {}
    for name, path in zip(manifest["cases"], expected_paths):
        assert path in by_path, f"{flavor}: missing basic case {path}"
        result = by_path[path]["result"]
        if result != "exited=0":
            assert name in ("mount", "umount"), f"{path}: unexpected non-zero exit {result}"
            nonzero_results[name] = result
        assert by_path[path]["unsupported_calls"] == [0, 0, 0], (
            f"{path}: {by_path[path]['unsupported_calls']}"
        )

    group_log = work_dir / f"basic-{flavor}.serial.log"
    group_log.write_text(segment, encoding="utf-8")

    upstream = {}
    upstream_passed = 0
    failed_cases = []
    if checker_dir is not None and checker_dir.is_dir():
        for name in manifest["cases"]:
            proc = subprocess.run(
                [sys.executable, "-B", str(root / "scripts/official-check.py"), str(group_log), str(checker_dir), name],
                capture_output=True,
                text=True,
                timeout=15,
            )
            verdict_lines = [
                line[len("upstream checker result: "):]
                for line in proc.stdout.splitlines()
                if line.startswith("upstream checker result: ")
            ]
            verdict = json.loads(verdict_lines[0]) if len(verdict_lines) == 1 else None
            passed = proc.returncode == 0 and verdict is not None and verdict.get("passed") == verdict.get("all")
            upstream[name] = {
                "passed": passed,
                "verdict": verdict,
            }
            if passed:
                upstream_passed += 1
            else:
                failed_cases.append(name)
        assert set(failed_cases).issubset({"mount", "umount"}), (
            f"basic-{flavor}: unexpected upstream failures: {failed_cases}"
        )
    return {
        "cases_executed": len(expected_paths),
        "nonzero_exits": nonzero_results,
        "upstream_checker_ran": bool(checker_dir is not None and checker_dir.is_dir()),
        "upstream_passed": upstream_passed if upstream else None,
        "upstream_failed": failed_cases if upstream else None,
    }


def check_ltp_group(flavor: str, segment: str, rows: list[dict]) -> dict:
    by_path = {row["path"]: row for row in rows}
    flavor_extra = EXTRA_LTP_MUSL if flavor == "musl" else EXTRA_LTP_GLIBC
    expected_ltp = EXPECTED_LTP + list(flavor_extra)
    added_ltp = ADDED_LTP + flavor_extra
    expected_paths = [f"/{flavor}/ltp/testcases/bin/{name}" for name in expected_ltp]
    assert [row["path"] for row in rows] == expected_paths, (
        f"ltp-{flavor}: unexpected case list {[row['path'] for row in rows]}"
    )
    for name, path in zip(expected_ltp, expected_paths):
        assert by_path[path]["result"] == "exited=0", f"{path}: {by_path[path]['result']}"
        assert segment.count(f"RUN LTP CASE {name}\n") == 1, f"{path}: missing RUN marker"
        assert segment.count(f"FAIL LTP CASE {name} : 0\n") == 1, f"{path}: missing FAIL..:0 marker"

    for name in added_ltp:
        case = re.search(
            rf"^RUN LTP CASE {name}\n(.*?)^FAIL LTP CASE {name} : 0$",
            segment,
            re.M | re.S,
        )
        assert case is not None, f"ltp-{flavor}/{name}: missing case boundaries"
        case_summaries = LTP_SUMMARY.findall(case[1])
        assert len(case_summaries) == 1, f"ltp-{flavor}/{name}: {case_summaries}"
        passed, failed, broken, _, _ = map(int, case_summaries[0])
        assert passed > 0 and failed == broken == 0, f"ltp-{flavor}/{name}: {case_summaries}"

    summaries = LTP_SUMMARY.findall(segment)
    assert len(summaries) >= 6 + len(added_ltp), (
        f"ltp-{flavor}: too few LTP Summary blocks: {len(summaries)}"
    )
    totals = {"passed": 0, "failed": 0, "broken": 0, "skipped": 0, "warnings": 0}
    for p, f, b, s, w in summaries:
        totals["passed"] += int(p)
        totals["failed"] += int(f)
        totals["broken"] += int(b)
        totals["skipped"] += int(s)
        totals["warnings"] += int(w)
    assert totals["failed"] == 0 and totals["broken"] == 0, f"ltp-{flavor}: {totals}"
    assert all(row["unsupported_calls"] == [0, 0, 0] for row in rows), (
        f"ltp-{flavor}: unexpected unsupported syscalls {[row['unsupported_calls'] for row in rows]}"
    )
    return {
        "cases_executed": len(expected_paths),
        "all_exited_zero": True,
        "summary_blocks": len(summaries),
        "totals": totals,
    }


def check_busybox_group(flavor: str, segment: str, command_row: dict) -> dict:
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["result"] == "exited=0", f"busybox-{flavor}: {command_row}"
    successes = re.findall(r"^testcase busybox (.+?) success\s*$", segment, re.M)
    failures = re.findall(r"^testcase busybox (.+?) fail\s*$", segment, re.M)
    assert len(successes) == 53 and len(failures) == 0, (
        f"busybox-{flavor}: success={len(successes)} fail={failures}"
    )

    free_marker = "testcase busybox free success"
    free_idx = segment.find(free_marker)
    assert free_idx >= 0, f"busybox-{flavor}: missing free marker"
    free_window = segment[max(0, free_idx - 600):free_idx]
    mem_match = re.findall(
        r"^Mem:\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s*$",
        free_window,
        re.M,
    )
    swap_match = re.findall(r"^Swap:\s+(\d+)\s+(\d+)\s+(\d+)\s*$", free_window, re.M)
    assert mem_match and swap_match, f"busybox-{flavor}: missing Mem/Swap output in {free_window!r}"
    total, used, free, shared, buff_cache, available = map(int, mem_match[-1])
    stotal, sused, sfree = map(int, swap_match[-1])
    assert 500_000 <= total <= 1_100_000, f"busybox-{flavor}: unexpected Mem total={total}"
    assert 0 < used < total and 0 < free < total, f"busybox-{flavor}: bad Mem used={used} free={free} total={total}"
    assert used + free + buff_cache == total, (
        f"busybox-{flavor}: used({used})+free({free})+buff({buff_cache}) != total({total})"
    )
    assert 0 < available <= total, f"busybox-{flavor}: bad available={available} total={total}"
    assert (stotal, sused, sfree) == (0, 0, 0), f"busybox-{flavor}: unexpected Swap {(stotal, sused, sfree)}"

    df_match = re.search(
        r"^/dev/vda\s+([1-9][0-9]*)\s+(\d+)\s+(\d+)\s+(\d+)%\s+/\s*$",
        segment,
        re.M,
    )
    assert df_match, f"busybox-{flavor}: missing root /dev/vda row in df output"

    hw_idx = segment.find("testcase busybox hwclock success")
    assert hw_idx >= 0
    hw_window = segment[max(0, hw_idx - 200):hw_idx]
    hw_match = re.findall(r"^.*\b2026\b.*$", hw_window, re.M)
    assert hw_match, f"busybox-{flavor}: missing 2026 hwclock line in {hw_window!r}"

    which_idx = segment.find("testcase busybox which ls success")
    assert which_idx >= 0
    which_window = segment[max(0, which_idx - 120):which_idx]
    assert "/bin/ls" in which_window.splitlines(), f"busybox-{flavor}: missing /bin/ls in {which_window!r}"

    dmesg_lines = re.findall(r"^kernel: .+$", segment, re.M)
    assert dmesg_lines, f"busybox-{flavor}: expected kernel-prefixed dmesg lines"

    return {
        "passed": len(successes),
        "failed": len(failures),
        "unsupported_calls": command_row["unsupported_calls"],
        "free": {
            "total": total,
            "used": used,
            "free": free,
            "shared": shared,
            "buff_cache": buff_cache,
            "available": available,
            "swap": [stotal, sused, sfree],
        },
        "df_root": {
            "blocks_1k": int(df_match.group(1)),
            "used_1k": int(df_match.group(2)),
            "available_1k": int(df_match.group(3)),
            "use_pct": int(df_match.group(4)),
        },
        "hwclock_sample": hw_match[-1].strip(),
        "which_ls": "/bin/ls",
        "dmesg_kernel_lines": len(dmesg_lines),
    }


def check_lua_group(flavor: str, segment: str, command_row: dict) -> dict:
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["result"] == "exited=0", f"lua-{flavor}: {command_row}"
    successes = re.findall(r"^testcase lua (.+?) success\s*$", segment, re.M)
    failures = re.findall(r"^testcase lua (.+?) fail\s*$", segment, re.M)
    assert len(successes) == 9 and len(failures) == 0, (
        f"lua-{flavor}: success={len(successes)} fail={failures}"
    )
    return {
        "passed": len(successes),
        "failed": len(failures),
        "unsupported_calls": command_row["unsupported_calls"],
    }


def check_network_group(kind: str, flavor: str, segment: str, command_row: dict, end: int) -> dict:
    label = f"{kind}-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result_at"] > end, f"{label}: command ended before END marker"
    results = re.findall(rf"^====== {kind} ([A-Z_]+) end: (\S+) ======$", segment, re.M)
    assert results == [(name, "success") for name in NETWORK_CASES[kind]], (
        f"{label}: unexpected results {results}"
    )
    result = command_row["result"]
    if kind == "iperf" and result != "exited=0":
        # The original script leaves its daemon in the process family.
        timeout = re.fullmatch(r"timed-out deadline=(\d+) observed=(\d+)", result)
        assert timeout is not None and int(timeout[2]) >= int(timeout[1]), (label, result)
    else:
        assert result == "exited=0", (label, result)
    return {"passed": len(results), "failed": 0, "unsupported_calls": [0, 0, 0], "command_result": result}


def check_libcbench_group(flavor: str, segment: str, command_row: dict, end: int) -> dict:
    label = f"libcbench-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result"] == "exited=0" and command_row["result_at"] > end, command_row

    headers = re.findall(r"^b_[a-z0-9_]+ \([^\n]*\)$", segment, re.M)
    assert headers == LIBCBENCH_CASES, f"{label}: unexpected case list {headers}"
    results = re.findall(
        r"^(b_[a-z0-9_]+ \([^\n]*\))\n[ \t]+time: (\d+\.\d+), "
        r"virt: \d+, res: \d+, dirty: \d+$",
        segment, re.M,
    )
    assert [case for case, _ in results] == LIBCBENCH_CASES, f"{label}: missing timing rows"
    seconds = [float(value) for _, value in results]
    assert all(time > 0 for time in seconds), f"{label}: non-positive measurement"
    return {
        "passed": len(results),
        "total_measured_seconds": round(sum(seconds), 6),
        "unsupported_calls": command_row["unsupported_calls"],
    }


def check_libctest_group(
    arch: str, flavor: str, segment: str, command_row: dict, end: int
) -> dict:
    label = f"libctest-{flavor}"
    expected_shell = (
        "/glibc/busybox" if arch == "loongarch64" and flavor == "musl" else f"/{flavor}/busybox"
    )
    assert command_row["path"] == expected_shell, command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result"] == "exited=0" and command_row["result_at"] > end, command_row

    cases = re.findall(
        r"^========== START entry-(static|dynamic)\.exe ([^\n]+) ==========\n"
        r"(.*?)"
        r"^========== END entry-\1\.exe \2 ==========$",
        segment,
        re.M | re.S,
    )
    counts = {"static": [0, 0], "dynamic": [0, 0]}
    failures = {"static": set(), "dynamic": set()}
    seen = set()
    for mode, name, body in cases:
        assert (mode, name) not in seen, f"{label}: duplicate {mode}/{name}"
        seen.add((mode, name))
        counts[mode][0] += 1
        pass_markers = len(re.findall(r"^Pass!$", body, re.M))
        fail_lines = re.findall(r"^FAIL .+$", body, re.M)
        if pass_markers == 1 and not fail_lines:
            counts[mode][1] += 1
        else:
            failures[mode].add(name)
            assert pass_markers == 0 and fail_lines, f"{label}/{mode}/{name}: ambiguous body"
    assert counts["static"][0] == 107 and counts["dynamic"][0] == 110, (
        f"{label}: expected 107 static and 110 dynamic cases, got {counts}"
    )
    if flavor == "musl":
        assert counts["static"][1] == 107 and counts["dynamic"][1] == 110, (
            f"{label}: expected 217/217 passed, got {counts}"
        )
    else:
        # Official pre-20250615 disk, run.mAiBweAp. Matching by name catches
        # regressions even when another case improves in the same run.
        common = set("""
            clocale_mbfuncs fnmatch fscanf fwscanf mbc pthread_cancel_points sscanf
            strftime strtol swprintf wcstol daemon_failure dn_expand_empty dn_expand_ptr_0
            fgetwc_buffering regex_ere_backref regex_escaped_high_byte setvbuf_unget
        """.split())
        if arch == "riscv64":
            common.add("printf_fmt_n")
        expected = {"static": common, "dynamic": common | {"pthread_cancel", "pthread_exit_cancel"}}
        for mode in expected:
            assert failures[mode] == expected[mode], (
                f"{label}/{arch}/{mode}: new failures {failures[mode] - expected[mode]}, "
                f"unexpected passes {expected[mode] - failures[mode]}"
            )
    return {
        "static_executed": counts["static"][0],
        "static_passed": counts["static"][1],
        "dynamic_executed": counts["dynamic"][0],
        "dynamic_passed": counts["dynamic"][1],
        "total_passed": counts["static"][1] + counts["dynamic"][1],
        "unsupported_calls": command_row["unsupported_calls"],
    }


IOZONE_SECTIONS = (
    ("automatic", ()),
    ("throughput write/read", ("initial writers", "rewriters", "readers", "re-readers")),
    ("throughput random-read", ("initial writers", "rewriters", "random readers", "random writers")),
    ("throughput read-backwards", ("initial writers", "rewriters", "reverse readers")),
    ("throughput stride-read", ("initial writers", "rewriters", "stride readers")),
    ("throughput fwrite/fread", ("fwriters", "freaders")),
    ("throughput pwrite/pread", ("pwrite writers", "pread readers")),
    ("throughtput pwritev/preadv", ()),
)
UNIXBENCH_TESTS = (
    "DHRY2",
    "WHETSTONE",
    "SYSCALL",
    "CONTEXT",
    "PIPE",
    "SPAWN",
    "EXECL",
    "FS_WRITE_SMALL",
    "FS_READ_SMALL",
    "FS_COPY_SMALL",
    "FS_WRITE_MIDDLE",
    "FS_READ_MIDDLE",
    "FS_COPY_MIDDLE",
    "FS_WRITE_BIG",
    "FS_READ_BIG",
    "FS_COPY_BIG",
    "ARITHOH",
    "SHORT",
    "INT",
    "LONG",
    "FLOAT",
    "DOUBLE",
    "HANOI",
    "EXEC",
)


def check_iozone_group(flavor: str, segment: str, command_row: dict, end: int) -> dict:
    label = f"iozone-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result"] == "exited=0" and command_row["result_at"] > end, command_row

    titles = list(re.finditer(r"^iozone (.+) measurements$", segment, re.M))
    assert [t[1] for t in titles] == [name for name, _ in IOZONE_SECTIONS], (
        f"{label}: unexpected iozone section titles {[t[1] for t in titles]}"
    )
    tp_re = re.compile(
        r"^[ \t]*(Children see|Parent sees) throughput for\s+4\s+([\w -]+?)"
        r"\s*=\s*(\d+(?:\.\d+)?) kB/sec[ \t]*$",
        re.M,
    )
    measured_sections = 0
    for idx, title in enumerate(titles):
        name, labels = IOZONE_SECTIONS[idx]
        stop = titles[idx + 1].start() if idx + 1 < len(titles) else len(segment)
        body = segment[title.end():stop]
        assert body.count("iozone test complete.") == 1, f"{label}/{name}: missing completion"
        if name == "automatic":
            rows = re.findall(r"^[ \t]*4096[ \t]+1((?:[ \t]+\d+){13})[ \t]*$", body, re.M)
            assert len(rows) == 1 and all(int(v) > 0 for v in rows[0].split()), f"{label}: bad auto row"
            measured_sections += 1
        elif name == "throughtput pwritev/preadv":
            assert "Selected test not available on the version." in body, f"{label}: unexpected vector body"
        else:
            metrics = {f"{rep}: {metric}": float(val) for rep, metric, val in tp_re.findall(body)}
            for rep in ("Children see", "Parent sees"):
                for metric in labels:
                    assert metrics.get(f"{rep}: {metric}", 0) > 0, (
                        f"{label}/{name}: missing {rep} {metric}"
                    )
            measured_sections += 1
    assert measured_sections == 7, f"{label}: expected 7 measured sections, got {measured_sections}"
    return {
        "sections_total": len(IOZONE_SECTIONS),
        "sections_measured": measured_sections,
        "vector_unavailable_in_release_binary": True,
        "unsupported_calls": command_row["unsupported_calls"],
    }


def check_unixbench_group(flavor: str, segment: str, command_row: dict, end: int) -> dict:
    label = f"unixbench-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result"] == "exited=0" and command_row["result_at"] > end, command_row

    measurements = {}
    for name, value in re.findall(
        r"^Unixbench ([A-Z0-9_]+) test\([^)]+\): (\d+(?:\.\d+)?)$", segment, re.M
    ):
        measurements[name] = float(value)
    missing = [name for name in UNIXBENCH_TESTS if measurements.get(name, 0) <= 0]
    assert not missing, f"{label}: missing/non-positive UnixBench results: {missing}"
    return {
        "tests_measured": len(UNIXBENCH_TESTS),
        "measurements": {name: measurements[name] for name in UNIXBENCH_TESTS},
        "unsupported_calls": command_row["unsupported_calls"],
    }


def check_cyclictest_group(
    arch: str, flavor: str, segment: str, command_row: dict, end: int
) -> dict:
    label = f"cyclictest-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["result_at"] > end, command_row
    assert (
        command_row["result"] == "exited=0" or command_row["result"].startswith("timed-out ")
    ), command_row
    # cyclictest probes optional get_mempolicy(236) once per run.
    assert command_row["unsupported_calls"] in ([0, 0, 0], [4, 236, 236]), command_row

    phases = ("NO_STRESS_P1", "NO_STRESS_P8", "STRESS_P1", "STRESS_P8")
    outcomes = {}
    for phase in phases:
        m = re.findall(rf"^====== cyclictest {phase} end: (success|fail) ======$", segment, re.M)
        assert len(m) == 1, f"{label}: missing/duplicate {phase} end marker"
        outcomes[phase] = m[0]
    if not (arch == "loongarch64" and flavor == "musl"):
        assert all(v == "success" for v in outcomes.values()), f"{label}: {outcomes}"
    kill_m = re.findall(r"^====== kill hackbench: (.+) ======$", segment, re.M)
    assert kill_m == ["success"], f"{label}: unexpected kill hackbench result {kill_m}"
    return {
        "phases": outcomes,
        "kill_hackbench": kill_m[0],
        "outer_result": command_row["result"],
        "unsupported_calls": command_row["unsupported_calls"],
    }


def check_lmbench_group(flavor: str, segment: str, command_row: dict, end: int) -> dict:
    label = f"lmbench-{flavor}"
    assert command_row["path"] == f"/{flavor}/busybox", command_row
    assert command_row["unsupported_calls"] == [0, 0, 0], command_row
    assert command_row["result"] == "exited=0" and command_row["result_at"] > end, command_row

    required_patterns = {
        "simple_syscall": r"^Simple syscall: (\d+(?:\.\d+)?) microseconds$",
        "simple_stat": r"^Simple stat: (\d+(?:\.\d+)?) microseconds$",
        "select_100": r"^Select on 100 fd's: (\d+(?:\.\d+)?) microseconds$",
        "prot_fault": r"^Protection fault: (\d+(?:\.\d+)?) microseconds$",
        "pipe_latency": r"^Pipe latency: (\d+(?:\.\d+)?) microseconds$",
        "fork_exit": r"^Process fork\+exit: (\d+(?:\.\d+)?) microseconds$",
        "write_bw": r"^File /var/tmp/XXX write bandwidth:(\d+(?:\.\d+)?) KB/sec$",
        "pipe_bw": r"^Pipe bandwidth: (\d+(?:\.\d+)?) MB/sec$",
    }
    metrics = {}
    for key, pat in required_patterns.items():
        m = re.findall(pat, segment, re.M)
        assert len(m) == 1 and float(m[0]) > 0, f"{label}: missing/non-positive {key}"
        metrics[key] = float(m[0])
    ctx_sizes = (2, 4, 8, 16, 24, 32, 64, 96)
    ctx = {}
    for size in ctx_sizes:
        m = re.findall(rf"^{size} (\d+(?:\.\d+)?)$", segment, re.M)
        assert len(m) >= 1 and float(m[-1]) > 0, f"{label}: missing lat_ctx size={size}"
        ctx[str(size)] = float(m[-1])
    return {
        "metrics": metrics,
        "lat_ctx_us": ctx,
        "unsupported_calls": command_row["unsupported_calls"],
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--arch", choices=("riscv64", "loongarch64"), required=True)
    parser.add_argument("--log", required=True)
    parser.add_argument("--qemu-status", type=int, required=True)
    parser.add_argument("--disk-before", required=True)
    parser.add_argument("--disk-after", required=True)
    parser.add_argument("--asset-sha256", required=True)
    parser.add_argument("--basic-checkers", default="")
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    log_path = Path(args.log)
    raw_bytes = log_path.read_bytes()
    text = raw_bytes.decode("utf-8", errors="replace").replace("\r\n", "\n")

    assert args.qemu_status == 0, f"QEMU status={args.qemu_status}"
    assert args.disk_before == args.disk_after, "disk SHA256 changed"
    assert "Gensokyo: PANIC:" not in text, "panic observed"
    assert "Gensokyo: TRAP " not in text, "trap observed"
    assert f"Gensokyo: boot ok (arch={args.arch})" in text, "missing boot ok"
    assert "Gensokyo: shutdown" in text, "missing shutdown"
    assert f"Gensokyo: boot plan finished: groups-run={len(EXPECTED_GROUPS)}" in text, (
        f"expected groups-run={len(EXPECTED_GROUPS)}"
    )
    assert namespace_heap_verified(text), "namespace heap check failed"
    frame_releases = re.findall(
        r"^Gensokyo: root namespace frames released: free=(\d+)->(\d+) balanced=(true|false)$",
        text,
        re.M,
    )
    assert len(frame_releases) == 1, f"expected 1 frame release audit, got {frame_releases}"
    assert frame_releases[0][0] == frame_releases[0][1] and frame_releases[0][2] == "true", (
        f"root namespace frames unbalanced: {frame_releases[0]}"
    )

    all_rows = parse_case_accounts(text)

    last_end = -1
    spans = {}
    for label in EXPECTED_GROUPS:
        start_marker = f"#### OS COMP TEST GROUP START {label} ####"
        end_marker = f"#### OS COMP TEST GROUP END {label} ####"
        assert text.count(start_marker) == 1, f"{label}: start marker count={text.count(start_marker)}"
        assert text.count(end_marker) == 1, f"{label}: end marker count={text.count(end_marker)}"
        begin = text.index(start_marker)
        finish = text.index(end_marker)
        assert last_end < begin < finish, f"{label}: out of order ({last_end}, {begin}, {finish})"
        last_end = finish
        spans[label] = (begin, finish)

    command_labels = [
        label for label in EXPECTED_GROUPS if not label.startswith(("basic-", "ltp-"))
    ]
    # Each basic group discovers 32 scored programs and one auxiliary ELF.
    expected_executions = (
        2 * (33 + len(EXPECTED_LTP))
        + len(EXTRA_LTP_MUSL)
        + len(EXTRA_LTP_GLIBC)
        + len(command_labels)
    )
    assert len(all_rows) == expected_executions, (
        f"expected {expected_executions} ELF executions, got {len(all_rows)}"
    )
    command_markers = re.findall(r"^Gensokyo: boot command: (.+)$", text, re.M)
    assert command_markers == command_labels, f"boot command order {command_markers} != {command_labels}"

    checker_dir = Path(args.basic_checkers) if args.basic_checkers else None
    work_dir = Path(args.out).parent
    groups_summary = {}
    for label in EXPECTED_GROUPS:
        kind, flavor = label.split("-", 1)
        begin, finish = spans[label]
        segment = text[begin:finish]
        group_rows = [row for row in all_rows if begin < row["start"] < finish]
        if kind == "basic":
            groups_summary[label] = check_basic_group(flavor, segment, group_rows, checker_dir, work_dir)
        elif kind == "ltp":
            groups_summary[label] = check_ltp_group(flavor, segment, group_rows)
        else:
            cmd_pos = text.index(f"Gensokyo: boot command: {label}\n")
            matching = [row for row in all_rows if cmd_pos < row["start"] < begin]
            assert len(matching) == 1, f"{label}: expected 1 command row before START, got {matching}"
            if kind == "busybox":
                groups_summary[label] = check_busybox_group(flavor, segment, matching[0])
            elif kind == "lua":
                groups_summary[label] = check_lua_group(flavor, segment, matching[0])
            elif kind == "libcbench":
                groups_summary[label] = check_libcbench_group(flavor, segment, matching[0], finish)
            elif kind == "libctest":
                groups_summary[label] = check_libctest_group(
                    args.arch, flavor, segment, matching[0], finish
                )
            elif kind == "iozone":
                groups_summary[label] = check_iozone_group(flavor, segment, matching[0], finish)
            elif kind == "unixbench":
                groups_summary[label] = check_unixbench_group(flavor, segment, matching[0], finish)
            elif kind == "cyclictest":
                groups_summary[label] = check_cyclictest_group(
                    args.arch, flavor, segment, matching[0], finish
                )
            elif kind == "lmbench":
                groups_summary[label] = check_lmbench_group(flavor, segment, matching[0], finish)
            else:
                groups_summary[label] = check_network_group(kind, flavor, segment, matching[0], finish)

    summary = {
        "schema": 1,
        "arch": args.arch,
        "asset_sha256": args.asset_sha256,
        "raw_disk_sha256": args.disk_before,
        "serial_sha256": hashlib.sha256(raw_bytes).hexdigest(),
        "qemu_status": args.qemu_status,
        "total_elf_executions": len(all_rows),
        "groups_order": EXPECTED_GROUPS,
        "root_namespace_frames_free": int(frame_releases[0][0]),
        "groups": groups_summary,
    }
    Path(args.out).write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"DEFAULT ENTRY PASS ({args.arch}): all {len(EXPECTED_GROUPS)} groups, workload checks and resource reclamation verified")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
