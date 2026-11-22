#!/usr/bin/env bash
# The offline self test of the checker of the VirtIO probe report.
#
# The test writes synthetic logs and gives them to the checker. It proves
# that the checker refuses a report with a missing line, a report with the
# wrong permissions, a report with a wrong count, a report with a repeated
# slot, a report with a repeated window, a report about another address, a
# report without the device of the disk, a report with a wrong name of the
# transport and a report of a run that died. It touches no disk and no
# machine: the logs are text files in a temporary directory.
#
# The checker has to refuse a report and say why. A report that makes the
# checker crash is a defect of the checker and not a refusal, so the test
# looks at the exit code and at the output of the checker.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 - "$work" <<'PYTHON'
import sys
from pathlib import Path

work = Path(sys.argv[1])
MAGIC = "0x74726976"
VENDOR = "0x554d4551"
WINDOWS = [0x10001000 + index * 0x1000 for index in range(8)]


def slot_line(index, device_id, version=1, name="legacy", address=None):
    address = WINDOWS[index] if address is None else address
    return (
        "Gensokyo: virtio probe: slot %d at 0x%x: magic=%s version=%d (%s) "
        "deviceid=%d vendorid=%s" % (index, address, MAGIC, version, name, device_id, VENDOR)
    )


def good_log(with_disk):
    lines = ["Gensokyo: boot ok (arch=riscv64)"]
    lines.append("Gensokyo: virtio probe: the device tree describes 8 candidate(s)")
    for index in range(8):
        device_id = 2 if (with_disk and index == 0) else 0
        lines.append(slot_line(index, device_id))
    devices = 1 if with_disk else 0
    lines.append(
        "Gensokyo: virtio probe: %d slot(s) with a device, %d block device(s), "
        "0 candidate(s) refused, 0 slot(s) with an unexpected magic value" % (devices, devices)
    )
    for address in WINDOWS:
        lines.append(
            "Gensokyo: virtio probe: the device window at 0x%x stays outside the user mode" % address
        )
        lines.append(
            "Gensokyo: virtio probe: a user page at 0x%x was refused: AlreadyMapped" % address
        )
    lines.append("Gensokyo: virtio probe: the user space gave its frames back: 261054 free frames")
    return "\n".join(lines) + "\n"


good = good_log(True)
(work / "good.log").write_text(good)
(work / "good-without-disk.log").write_text(good_log(False))

# A report with one slot line removed.
missing = "\n".join(
    line for line in good.splitlines() if "slot 3 at" not in line
) + "\n"
(work / "missing-slot.log").write_text(missing)

# A report in which the device window is reachable from the user mode.
reachable = good.replace(
    "the device window at 0x10002000 stays outside the user mode",
    "the device window at 0x10002000 has the wrong permissions",
)
(work / "wrong-permissions.log").write_text(reachable)

# A report with a wrong count of the block devices.
wrong_count = good.replace("1 block device(s)", "2 block device(s)")
(work / "wrong-count.log").write_text(wrong_count)

# A report of a run that died.
died = good.replace("Gensokyo: boot ok (arch=riscv64)", "Gensokyo: PANIC: something went wrong")
(work / "died.log").write_text(died)

# A report that names the same slot twice.
duplicate_slot = good + slot_line(3, 0) + "\n"
(work / "duplicate-slot.log").write_text(duplicate_slot)

# A report that names the same device window twice.
duplicate_window = good + (
    "Gensokyo: virtio probe: the device window at 0x10001000 stays outside the user mode\n"
)
(work / "duplicate-window.log").write_text(duplicate_window)

# A report that puts a slot at another address.
changed_address = good.replace(
    "slot 2 at 0x10003000:", "slot 2 at 0x10009000:"
)
(work / "changed-address.log").write_text(changed_address)

# A report without the device of the disk, in the mode with a disk and in the
# mode without a disk.
without_device = "\n".join(
    line for line in good.splitlines() if "slot 0 at" not in line
) + "\n"
(work / "missing-device.log").write_text(without_device)

# A report that calls the legacy transport a modern one.
wrong_transport = good.replace(
    slot_line(0, 2), slot_line(0, 2, name="modern"), 1
)
(work / "wrong-transport-name.log").write_text(wrong_transport)

# A report with a wrong number of candidates.
wrong_candidates = good.replace("describes 8 candidate(s)", "describes 7 candidate(s)")
(work / "wrong-candidates.log").write_text(wrong_candidates)

# A report with the summary twice.
duplicate_summary = good + (
    "Gensokyo: virtio probe: 1 slot(s) with a device, 1 block device(s), "
    "0 candidate(s) refused, 0 slot(s) with an unexpected magic value\n"
)
(work / "duplicate-summary.log").write_text(duplicate_summary)
PYTHON

expect() {
    local log=$1
    local mode=$2
    local expected=$3
    local name=$4
    local output="$work/output.txt"
    local status=0
    python3 scripts/check-virtio-probe.py "$log" "$mode" >"$output" 2>&1 || status=$?
    if [[ "$expected" == "pass" ]]; then
        if [[ "$status" != 0 ]]; then
            echo "FAIL: the checker refused the report that has to pass: $name"
            cat "$output"
            exit 1
        fi
    else
        if [[ "$status" == 0 ]]; then
            echo "FAIL: the checker accepted a report that has to fail: $name"
            exit 1
        fi
        if [[ "$status" != 1 ]]; then
            echo "FAIL: the checker did not refuse the report normally (status=$status): $name"
            cat "$output"
            exit 1
        fi
        if grep -q "Traceback" "$output"; then
            echo "FAIL: the checker crashed instead of refusing the report: $name"
            cat "$output"
            exit 1
        fi
        if ! grep -q "^FAIL:" "$output"; then
            echo "FAIL: the checker refused the report without saying why: $name"
            cat "$output"
            exit 1
        fi
    fi
    echo "ok: the checker $expected the report: $name"
}

expect "$work/good.log" with-disk pass "a report that shows what the run has to show"
expect "$work/good-without-disk.log" without-disk pass "a report of a run without a disk"
expect "$work/missing-slot.log" with-disk fail "a report with a removed slot line"
expect "$work/wrong-permissions.log" with-disk fail "a report with the wrong permissions"
expect "$work/wrong-count.log" with-disk fail "a report with a wrong count"
expect "$work/died.log" with-disk fail "a report of a run that died"
expect "$work/duplicate-slot.log" with-disk fail "a report that names a slot twice"
expect "$work/duplicate-window.log" with-disk fail "a report that names a window twice"
expect "$work/changed-address.log" with-disk fail "a report that puts a slot at another address"
expect "$work/missing-device.log" with-disk fail "a report without the device of the disk"
expect "$work/missing-device.log" without-disk fail "a report without the slot zero"
expect "$work/wrong-transport-name.log" with-disk fail "a report with the wrong name of the transport"
expect "$work/wrong-candidates.log" with-disk fail "a report with a wrong number of candidates"
expect "$work/duplicate-summary.log" with-disk fail "a report with the summary twice"

echo "VIRTIO PROBE CHECKER SELFTEST OK"
