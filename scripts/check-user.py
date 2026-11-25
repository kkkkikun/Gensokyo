#!/usr/bin/env python3
"""Validate the restricted user-mode probe results from a real QEMU run.

The probes are project probes, not official competition tests: they run a
hand-written user program in a separate user address space and check the
system-call results, the protection behaviour and the frame reclamation.

The scenarios run repeatedly inside one QEMU instance. The checker requires
three rounds, so a mechanism that only works once, or that leaks frames over
time, fails here. Two directed checks are counted separately, because they
cover invariants the scenarios do not reach: the initial general purpose
registers and the behaviour of a user program that breaks its own stack
pointer.
"""

import json
import re
import sys
from pathlib import Path

log_path = sys.argv[1]
arch = sys.argv[2] if len(sys.argv) > 2 else "riscv64"
assert arch in ("riscv64", "loongarch64"), f"unsupported arch: {arch}"
text = Path(log_path).read_text()

ROUNDS = 3
if arch == "riscv64":
    SCENARIO_NAMES = [
        "write-exit",
        "syscall-errors",
        "noexec-page",
        "readonly-page",
        "kernel-read",
        "kernel-write",
        "uname-pointer",
        "brk-grow",
        "brk-shrink",
        "brk-budget",
        "gettimeofday",
        "nanosleep",
    ]
    EXPECTED = {
        "write-exit": ("exited", "exit", None, None),
        "syscall-errors": ("exited", "exit", None, None),
        "noexec-page": ("faulted", "fault", 12, 0x4000),
        "readonly-page": ("faulted", "fault", 15, 0x5000),
        "kernel-read": ("faulted", "fault", 13, 0x80200000),
        "kernel-write": ("faulted", "fault", 15, 0x80200000),
        "uname-pointer": ("exited", "exit", None, None),
        "brk-grow": ("exited", "exit", None, None),
        "brk-shrink": ("faulted", "fault", 15, 0x3000),
        "brk-budget": ("faulted", "fault", 13, 0x5000),
        "gettimeofday": ("exited", "exit", None, None),
        "nanosleep": ("exited", "exit", None, None),
    }
    EXPECTED_EXEC_NAME = "noexec-page"
else:
    SCENARIO_NAMES = [
        "write-exit",
        "syscall-errors",
        "unmapped-exec",
        "readonly-page",
        "kernel-read",
        "kernel-write",
        "uname-pointer",
        "brk-grow",
        "brk-shrink",
        "brk-budget",
        "gettimeofday",
        "nanosleep",
    ]
    EXPECTED = {
        "write-exit": ("exited", "exit", None, None),
        "syscall-errors": ("exited", "exit", None, None),
        "unmapped-exec": ("faulted", "fault", 3, 0x4000),
        "readonly-page": ("faulted", "fault", 4, 0x5000),
        "kernel-read": ("faulted", "fault", 7, 0x80200000),
        "kernel-write": ("faulted", "fault", 7, 0x80200000),
        "uname-pointer": ("exited", "exit", None, None),
        "brk-grow": ("exited", "exit", None, None),
        "brk-shrink": ("faulted", "fault", 2, 0x3000),
        "brk-budget": ("faulted", "fault", 1, 0x5000),
        "gettimeofday": ("exited", "exit", None, None),
        "nanosleep": ("exited", "exit", None, None),
    }
    EXPECTED_EXEC_NAME = "unmapped-exec"

# The user program is copied to the first user page.
CODE_PAGE_LOW = 0x1000
CODE_PAGE_HIGH = 0x2000

# Where the faulting program counter must point for every scenario. The user
# program is copied to the first user page, so the data faults report a
# program counter inside that page. The instruction fault is reported at the
# jump target itself, because the jump is not a branch and the hardware
# reports the instruction address that could not be fetched.
EXPECTED_PC_PAGE = {
    "write-exit": None,
    "syscall-errors": None,
    EXPECTED_EXEC_NAME: (0x4000, 0x5000),
    "readonly-page": (CODE_PAGE_LOW, CODE_PAGE_HIGH),
    "kernel-read": (CODE_PAGE_LOW, CODE_PAGE_HIGH),
    "kernel-write": (CODE_PAGE_LOW, CODE_PAGE_HIGH),
    "brk-shrink": (CODE_PAGE_LOW, CODE_PAGE_HIGH),
    "brk-budget": (CODE_PAGE_LOW, CODE_PAGE_HIGH),
}

report_pattern = re.compile(
    r"^Gensokyo: user probe "
    r"(?:round=(?P<round>\d+)/(?P<rounds>\d+) scenario=(?P<scenario>\S+)"
    r"|check=(?P<check>\S+)) "
    r"outcome=(?P<outcome>\S+) exit-code=(?P<code>\S+) fault-cause=(?P<cause>\S+) "
    r"fault-address=(?P<address>\S+) fault-pc=(?P<pc>\S+) expected=(?P<expected>\S+) "
    r"matched=(?P<matched>\S+) reclaimed=(?P<reclaimed>\S+) "
    r"free-before=(?P<before>\d+) free-after=(?P<after>\d+)$",
    re.M,
)
reports = [match.groupdict() for match in report_pattern.finditer(text)]
scenarios = [r for r in reports if r["scenario"] is not None]
checks = [r for r in reports if r["check"] is not None]
assert len(scenarios) == ROUNDS * len(SCENARIO_NAMES), (
    f"expected {ROUNDS * len(SCENARIO_NAMES)} user probe scenario lines, "
    f"found {len(scenarios)}"
)
assert len(checks) == 2, f"expected 2 directed check lines, found {len(checks)}"

# Every round runs the same scenarios in the same order.
for index, row in enumerate(scenarios):
    name = row["scenario"]
    assert int(row["rounds"]) == ROUNDS, "unexpected number of rounds in a scenario line"
    assert int(row["round"]) == index // len(SCENARIO_NAMES) + 1, (
        f"scenario {name} is out of order in round {row['round']}"
    )
    assert name == SCENARIO_NAMES[index % len(SCENARIO_NAMES)], (
        f"unexpected scenario {name} in round {row['round']}"
    )
    want_outcome, want_expected, want_cause, want_address = EXPECTED[name]
    assert row["outcome"] == want_outcome, (
        f"scenario {name} outcome mismatch: {row['outcome']}"
    )
    assert row["expected"] == want_expected, (
        f"scenario {name} expectation mismatch: {row['expected']}"
    )
    assert row["matched"] == "true", f"scenario {name} did not match its expectation"
    assert row["reclaimed"] == "true", f"scenario {name} did not reclaim its frames"
    assert row["before"] == row["after"], (
        f"scenario {name} leaked {int(row['before']) - int(row['after'])} frames"
    )
    if want_cause is None:
        assert row["code"] == "0", f"scenario {name} exit code mismatch: {row['code']}"
        assert (
            row["cause"] == "-" and row["address"] == "-" and row["pc"] == "-"
        ), f"scenario {name} reported fault details for a clean exit"
    else:
        assert row["code"] == "-", f"scenario {name} reported an exit code for a fault"
        assert int(row["cause"]) == want_cause, (
            f"scenario {name} fault cause mismatch: {row['cause']}"
        )
        assert int(row["address"], 16) == want_address, (
            f"scenario {name} fault address mismatch: {row['address']}"
        )
        pc_page = EXPECTED_PC_PAGE[name]
        assert pc_page is not None, f"scenario {name} has no program counter expectation"
        assert pc_page[0] <= int(row["pc"], 16) < pc_page[1], (
            f"scenario {name} fault program counter outside the expected range: {row['pc']}"
        )

# The two directed checks.
directed = {}
for row in checks:
    name = row["check"]
    assert name in ("gpr-init", "invalid-sp"), f"unknown directed check {name}"
    assert name not in directed, f"directed check {name} ran twice"
    assert row["outcome"] == "exited", (
        f"directed check {name} did not exit cleanly: {row['outcome']}"
    )
    assert row["code"] == "0", f"directed check {name} exit code mismatch: {row['code']}"
    assert row["expected"] == "exit", (
        f"directed check {name} expectation mismatch: {row['expected']}"
    )
    assert row["matched"] == "true", f"directed check {name} did not match its expectation"
    assert row["reclaimed"] == "true", f"directed check {name} did not reclaim its frames"
    assert row["before"] == row["after"], f"directed check {name} leaked frames"
    directed[name] = True
assert set(directed) == {"gpr-init", "invalid-sp"}, "missing directed checks"

# The broken user stack pointer must still land in the trusted trap stack.
trap_checks = re.findall(
    r"^Gensokyo: user probe trap-check=(\S+) trap-frame=(0x[0-9a-f]+|-) "
    r"trap-stack=(0x[0-9a-f]+)\.\.(0x[0-9a-f]+|-) interrupted-sp=(0x[0-9a-f]+|-) "
    r"frame-in-stack=(\S+)$",
    text,
    re.M,
)
assert len(trap_checks) == 1, f"expected one trap frame check, found {len(trap_checks)}"
name, frame, stack_low, stack_high, interrupted_sp, in_stack = trap_checks[0]
assert name == "invalid-sp", f"unexpected trap frame check {name}"
assert in_stack == "true", "the invalid user stack pointer moved the trap frame"
assert interrupted_sp == "0x0", (
    f"the interrupted user stack pointer was not the broken value: {interrupted_sp}"
)
frame_address = int(frame, 16)
assert int(stack_low, 16) <= frame_address < int(stack_high, 16), (
    "the trap frame is not inside the trusted trap stack"
)

# The frames of the repeated rounds must not grow.
round_starts = re.findall(
    r"^Gensokyo: user probe round-start=(\d+)/(\d+) free-at-start=(\d+)$", text, re.M
)
assert len(round_starts) == ROUNDS, (
    f"expected {ROUNDS} round markers, found {len(round_starts)}"
)
assert [int(r[0]) for r in round_starts] == list(range(1, ROUNDS + 1))
free_at_start = [int(r[2]) for r in round_starts]
assert len(set(free_at_start)) == 1, (
    f"the free frame count changed between rounds: {free_at_start}"
)
# The count at the start of a round must equal the count before the first
# scenario of that round, and the count after the last scenario of a round must
# equal the count at the start of the next round.
for index in range(ROUNDS):
    first_before = int(scenarios[index * len(SCENARIO_NAMES)]["before"])
    last_after = int(scenarios[(index + 1) * len(SCENARIO_NAMES) - 1]["after"])
    assert first_before == free_at_start[index], (
        f"round {index + 1} changed the free frame count before its first scenario"
    )
    if index + 1 < ROUNDS:
        assert last_after == free_at_start[index + 1], (
            f"round {index + 1} left {free_at_start[index] - last_after} frames behind"
        )

summary = re.search(
    r"^Gensokyo: user probe summary rounds=(\d+) scenarios-per-round=(\d+) passed=(\d+) "
    r"failed=(\d+) checks-passed=(\d+) checks-failed=(\d+)$",
    text,
    re.M,
)
assert summary, "missing user probe summary"
assert summary.group(1) == str(ROUNDS), "probe summary round count mismatch"
assert summary.group(2) == str(len(SCENARIO_NAMES)), "probe summary scenario count mismatch"
assert summary.group(3) == str(ROUNDS * len(SCENARIO_NAMES)), "probe summary pass count mismatch"
assert summary.group(4) == "0", "probe summary failure count mismatch"
assert summary.group(5) == "2", "probe summary directed check count mismatch"
assert summary.group(6) == "0", "probe summary directed check failure count mismatch"

# The user program wrote through the write system call to both descriptors.
# Each round writes three times to stdout and once to stderr.
assert text.count("user-probe-write-stdout") == 3 * ROUNDS, "unexpected stdout write count"
assert text.count("user-probe-write-stderr") == ROUNDS, "unexpected stderr write count"

exits = re.findall(
    r"^Gensokyo: user program exited with code (-?\d+)$", text, re.M
)
# Every scenario that ends with an exit adds one exit code per round, and the
# two directed checks add one each.
EXITING_SCENARIOS = sum(
    1 for name in SCENARIO_NAMES if EXPECTED[name][0] == "exited"
)
assert len(exits) == EXITING_SCENARIOS * ROUNDS + 2, (
    f"unexpected number of exits: {len(exits)}"
)
assert set(exits) == {"0"}, f"unexpected exit codes: {exits}"

faults = re.findall(
    r"^Gensokyo: user fault cause=(\d+) fault-address=(0x[0-9a-f]+) epc=(0x[0-9a-f]+)$",
    text,
    re.M,
)
# Every scenario that ends in a fault adds one fault per round.
FAULTING_SCENARIOS = sum(
    1 for name in SCENARIO_NAMES if EXPECTED[name][0] == "faulted"
)
EXPECTED_CAUSES = [EXPECTED[name][2] for name in SCENARIO_NAMES if EXPECTED[name][0] == "faulted"]
assert len(faults) == FAULTING_SCENARIOS * ROUNDS, (
    f"unexpected number of user faults: {len(faults)}"
)
assert [int(cause) for cause, _, _ in faults] == EXPECTED_CAUSES * ROUNDS, (
    f"unexpected fault causes: {[cause for cause, _, _ in faults]}"
)

# The kernel call environment must survive every user run.
environments = re.findall(
    r"^Gensokyo: user mode returned gp=(0x[0-9a-f]+) tp=(0x[0-9a-f]+) "
    r"gp-before=(0x[0-9a-f]+) tp-before=(0x[0-9a-f]+)$",
    text,
    re.M,
)
assert len(environments) == ROUNDS * len(SCENARIO_NAMES) + 2, (
    f"unexpected number of user mode returns: {len(environments)}"
)
for gp, tp, gp_before, tp_before in environments:
    assert gp == gp_before, f"the kernel gp changed across a user run: {gp} != {gp_before}"
    assert tp == tp_before, f"the kernel tp changed across a user run: {tp} != {tp_before}"

# The kernel survived the user faults and finished the normal boot path.
assert f"Gensokyo: boot ok (arch={arch})" in text, "kernel did not finish the boot"
assert "Gensokyo: shutdown" in text
assert "Gensokyo: PANIC:" not in text, "kernel panicked during a user probe"
assert "Gensokyo: TRAP " not in text, "kernel took a fatal exception during a user probe"

Path(log_path).with_suffix(".check.json").write_text(
    json.dumps(
        {
            "arch": arch,
            "rounds": ROUNDS,
            "scenarios": len(scenarios),
            "directed_checks": len(checks),
            "passed": int(summary.group(3)),
            "failed": int(summary.group(4)),
            "checks_passed": int(summary.group(5)),
            "checks_failed": int(summary.group(6)),
            "free_frames_at_round_start": free_at_start,
            "fault_causes": [int(cause) for cause, _, _ in faults],
            "exit_codes": [int(code) for code in exits],
            "invalid_sp_trap_frame": frame,
            "invalid_sp_trap_stack": [stack_low, stack_high],
        },
        indent=2,
    )
    + "\n"
)
print(
    "PASS: %s/user-probe: %d rounds of %d scenarios, %d directed checks, "
    "system-call results, protection faults and frame reclamation"
    % (arch, ROUNDS, len(SCENARIO_NAMES), len(checks))
)
