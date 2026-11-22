#!/usr/bin/env python3
"""Check the report of the VirtIO identity probe against what it must show.

The checker reads the log of a probe run and verifies the facts that the run
has to show: the boot finished, the machine answered on every slot of the
window, the device window stayed outside the user mode, and the counts of the
report match the slots of the log. It judges the log alone, and it never
writes to a disk.

The checker is strict about the shape of the report. Every line of the report
has to be there exactly once, every slot has to carry the address of its own
window, and the set of the addresses of the windows has to be the set of the
eight slots of the platform. A report with an extra line, with a repeated
line, with a missing line or with a line about another address is refused.

Exit codes:
  0  the report shows what the run has to show
  1  the report does not show it (a normal refusal, with the reasons)
  2  the checker was called with wrong arguments
  3  the checker could not judge the report at all

Usage: check-virtio-probe.py <log> <with-disk|without-disk|with-disk-modern|without-disk-modern>
"""

import re
import sys
from pathlib import Path

# The window of the memory mapped slots of the platform.
SLOT_COUNT = 8
SLOT_BASE = 0x10001000
SLOT_SIZE = 4096
# The magic value of the transport of the machine.
MAGIC = 0x74726976
# The vendor of the block device of the machine.
VENDOR = 0x554D4551
# The identifier of a block device.
DEVICE_ID_BLOCK = 2
# The two versions of the transport and the names that the report uses.
LEGACY = 1
MODERN = 2
TRANSPORT_NAMES = {LEGACY: "legacy", MODERN: "modern"}

# The mode says which disk was attached and which version of the transport
# the machine answered with. The machine of the platform answers with the
# legacy version; a modern machine gets a mode of its own, so that a report
# of one of them is never accepted for the other.
MODES = {
    "with-disk": (True, LEGACY),
    "without-disk": (False, LEGACY),
    "with-disk-modern": (True, MODERN),
    "without-disk-modern": (False, MODERN),
}


def main(argv):
    if len(argv) < 2:
        print("Usage: check-virtio-probe.py <log> <mode>")
        return 2
    log_path = Path(argv[1])
    mode = argv[2] if len(argv) > 2 else "with-disk"
    if mode not in MODES:
        print("FAIL: the mode must be one of %s" % ", ".join(sorted(MODES)))
        return 2
    with_disk, expected_version = MODES[mode]

    try:
        text = log_path.read_text(errors="replace")
    except OSError as error:
        print("FAIL: the checker could not read the report: %s" % error)
        return 3

    failures = []

    def require(condition, message):
        if not condition:
            failures.append(message)

    # The boot has to finish and the kernel must not have died.
    require("Gensokyo: boot ok (arch=riscv64)" in text, "the boot did not finish")
    require("Gensokyo: PANIC" not in text, "the kernel panicked")
    require("Gensokyo: TRAP " not in text, "the kernel took a fatal exception")
    require("the virtio probe failed" not in text, "the probe reported a failure")

    # The machine answers on every slot of the window, and it answers exactly
    # once on every one of them.
    slot_pattern = re.compile(
        r"^Gensokyo: virtio probe: slot (\d+) at (0x[0-9a-f]+): "
        r"magic=(0x[0-9a-f]+) version=(\d+) \((\w+)\) deviceid=(\d+) vendorid=(0x[0-9a-f]+)$",
        re.M,
    )
    matches = list(slot_pattern.finditer(text))
    require(
        len(matches) == SLOT_COUNT,
        "the log holds %d slot lines instead of %d" % (len(matches), SLOT_COUNT),
    )
    slots = {}
    for match in matches:
        number = int(match.group(1))
        require(
            number not in slots,
            "the slot %d is reported more than once" % number,
        )
        slots[number] = match
    require(
        sorted(slots) == list(range(SLOT_COUNT)),
        "the slots of the log are not the %d slots of the window: %s"
        % (SLOT_COUNT, sorted(slots)),
    )

    for number in range(SLOT_COUNT):
        match = slots.get(number)
        if match is None:
            require(False, "the log holds no line for the slot %d" % number)
            continue
        address = int(match.group(2), 16)
        expected_address = SLOT_BASE + number * SLOT_SIZE
        require(
            address == expected_address,
            "the slot %d is at %s instead of %s"
            % (number, match.group(2), hex(expected_address)),
        )
        require(
            int(match.group(3), 16) == MAGIC,
            "the slot %d answered with the magic value %s" % (number, match.group(3)),
        )
        version = int(match.group(4))
        name = match.group(5)
        require(
            version in TRANSPORT_NAMES,
            "the slot %d answered with the unknown transport version %d" % (number, version),
        )
        require(
            TRANSPORT_NAMES.get(version) == name,
            "the slot %d answered with the version %d and the name %s"
            % (number, version, name),
        )
        require(
            version == expected_version,
            "the slot %d answered with the version %d instead of %d"
            % (number, version, expected_version),
        )
        device_id = int(match.group(6))
        if with_disk:
            expected_device = DEVICE_ID_BLOCK if number == 0 else 0
            require(
                device_id == expected_device,
                "the slot %d holds the device %d instead of %d"
                % (number, device_id, expected_device),
            )
        else:
            require(
                device_id == 0,
                "the slot %d holds a device although no disk was attached" % number,
            )
        if with_disk and number == 0:
            require(
                int(match.group(7), 16) == VENDOR,
                "the slot 0 does not report the vendor of the machine",
            )

    # The device tree describes the eight slots of the platform, and the
    # report says so exactly once.
    candidates = re.findall(
        r"^Gensokyo: virtio probe: the device tree describes (\d+) candidate\(s\)$",
        text,
        re.M,
    )
    require(
        len(candidates) == 1,
        "the log holds %d lines about the number of candidates instead of 1"
        % len(candidates),
    )
    for value in candidates:
        require(
            int(value) == SLOT_COUNT,
            "the report counts %s candidates instead of %d" % (value, SLOT_COUNT),
        )

    # The summary of the run is there exactly once and it is right.
    summaries = re.findall(
        r"^Gensokyo: virtio probe: (\d+) slot\(s\) with a device, (\d+) block device\(s\), "
        r"(\d+) candidate\(s\) refused, (\d+) slot\(s\) with an unexpected magic value$",
        text,
        re.M,
    )
    require(
        len(summaries) == 1,
        "the log holds %d summary lines instead of 1" % len(summaries),
    )
    expected_devices = 1 if with_disk else 0
    for summary in summaries:
        devices, blocks, refused, unexpected = (int(value) for value in summary)
        require(
            devices == expected_devices,
            "the report counts %d devices instead of %d" % (devices, expected_devices),
        )
        require(
            blocks == expected_devices,
            "the report counts %d block devices instead of %d"
            % (blocks, expected_devices),
        )
        require(refused == 0, "the report counts %d refused candidates" % refused)
        require(
            unexpected == 0,
            "the report counts %d unexpected magic values" % unexpected,
        )

    # The device window stays outside the user mode and no user page replaces
    # it. Every window of the slots is named exactly once, and no other
    # address is named at all.
    expected_addresses = {
        "0x%x" % (SLOT_BASE + number * SLOT_SIZE) for number in range(SLOT_COUNT)
    }
    # Every window of the slots is named exactly once with the wording of a
    # window that stayed outside the user mode, and no other address is named
    # at all: a line with another wording would leave the count of the
    # windows wrong.
    windows = re.findall(
        r"^Gensokyo: virtio probe: the device window at (0x[0-9a-f]+) "
        r"stays outside the user mode$",
        text,
        re.M,
    )
    mentions = re.findall(
        r"^Gensokyo: virtio probe: the device window at (0x[0-9a-f]+)", text, re.M
    )
    require(
        len(windows) == SLOT_COUNT,
        "the log holds %d window checks instead of %d" % (len(windows), SLOT_COUNT),
    )
    require(
        len(mentions) == SLOT_COUNT,
        "the log mentions %d device windows instead of %d"
        % (len(mentions), SLOT_COUNT),
    )
    require(
        set(windows) == expected_addresses,
        "the device windows of the log are not the %d windows of the slots: %s"
        % (SLOT_COUNT, sorted(set(windows))),
    )
    refused = re.findall(
        r"^Gensokyo: virtio probe: a user page at (0x[0-9a-f]+) "
        r"was refused: AlreadyMapped$",
        text,
        re.M,
    )
    refusals = re.findall(
        r"^Gensokyo: virtio probe: a user page at (0x[0-9a-f]+)", text, re.M
    )
    require(
        len(refused) == SLOT_COUNT,
        "the log holds %d refused user pages instead of %d"
        % (len(refused), SLOT_COUNT),
    )
    require(
        len(refusals) == SLOT_COUNT,
        "the log mentions %d user pages instead of %d"
        % (len(refusals), SLOT_COUNT),
    )
    require(
        set(refused) == expected_addresses,
        "the refused user pages of the log are not the %d pages of the slots: %s"
        % (SLOT_COUNT, sorted(set(refused))),
    )
    frames = re.findall(
        r"^Gensokyo: virtio probe: the user space gave its frames back", text, re.M
    )
    require(
        len(frames) == 1,
        "the log holds %d lines about the frames of the user space instead of 1"
        % len(frames),
    )

    if failures:
        for failure in failures:
            print("FAIL: %s" % failure)
        return 1
    print("PASS: the probe report of %s shows what the run has to show" % log_path)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except Exception as error:  # noqa: BLE001 - the checker must never crash
        print("FAIL: the checker could not judge the report: %r" % error)
        sys.exit(3)
