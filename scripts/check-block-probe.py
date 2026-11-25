#!/usr/bin/env python3
"""Check the report of the block probe against the file that was attached.

The checker reads the log of a probe run and the raw file that the run had
attached, and it compares the bytes that the kernel read with the bytes of
the file. The kernel knows nothing about the content of the file: it prints
the bytes that the device gave it, and this checker compares them.

The checker is strict about the shape of the report. Every read has to be
there exactly once, the sector outside of the device has to be refused before
it reaches the device, and the memory of the arena has to be the same before
and after the reads.

Exit codes:
  0  the report shows what the run has to show
  1  the report does not show it (a normal refusal, with the reasons)
  2  the checker was called with wrong arguments
  3  the checker could not judge the report at all

Usage: check-block-probe.py <log> <with-disk|without-disk|budget|timeout> <fixture> [riscv64|loongarch64]
"""

import re
import sys
from pathlib import Path

SECTOR_SIZE = 512
# The sectors that the probe reads. The first one is read twice.
EXPECTED_SECTORS = [0, 2, 7, 0]


def main(argv):
    if len(argv) < 4:
        print("Usage: check-block-probe.py <log> <mode> <fixture> [arch]")
        return 2
    log_path = Path(argv[1])
    mode = argv[2]
    fixture_path = Path(argv[3])
    arch = argv[4] if len(argv) >= 5 else "riscv64"
    if arch not in ("riscv64", "loongarch64"):
        print("FAIL: arch must be riscv64 or loongarch64")
        return 2
    if mode not in ("with-disk", "without-disk", "budget", "timeout"):
        print("FAIL: the mode must be with-disk, without-disk, budget or timeout")
        return 2
    expected_queue_records = 1 if arch == "riscv64" else 2

    try:
        text = log_path.read_text(errors="replace")
        fixture = fixture_path.read_bytes()
    except OSError as error:
        print("FAIL: the checker could not read its input: %s" % error)
        return 3

    failures = []

    def require(condition, message):
        if not condition:
            failures.append(message)

    # The boot has to finish and the kernel must not have died.
    require("Gensokyo: boot ok (arch=%s)" % arch in text, "the boot did not finish")
    require("Gensokyo: PANIC" not in text, "the kernel panicked")
    require("Gensokyo: TRAP " not in text, "the kernel took a fatal exception")

    reads = re.findall(
        r"^Gensokyo: block probe: sector (\d+): ([0-9a-f]*)$", text, re.M
    )

    if mode == "without-disk":
        # Without a disk every slot stays empty and the kernel says so.
        require(
            "Gensokyo: block probe: no block device behind a slot of the platform: NoDevice"
            in text,
            "the kernel did not report that there is no block device",
        )
        require(len(reads) == 0, "the kernel read %d sector(s) without a disk" % len(reads))
        require(
            "Gensokyo: block probe: the capacity is" not in text,
            "the kernel announced a capacity although there is no device",
        )
    elif mode == "timeout":
        # The driver submitted a real request, but it did not trust the
        # completion of the device. It has to report the timeout, refuse the
        # next request, keep the device and the request and refuse to take the
        # device over again.
        expected_location = (
            "Gensokyo: block probe: the block device is at pci "
            if arch == "loongarch64"
            else "Gensokyo: block probe: the block device is at "
        )
        require(
            expected_location in text,
            "the kernel did not find the block device",
        )
        require(len(reads) == 0, "the kernel read %d sector(s) in the timeout run" % len(reads))
        timeouts = re.findall(
            r"^Gensokyo: block probe: the timeout test: the request was not confirmed: Timeout, "
            r"the requests submitted: (\d+)$",
            text,
            re.M,
        )
        require(len(timeouts) == 1, "the log holds %d timeout lines instead of 1" % len(timeouts))
        for value in timeouts:
            require(int(value) == 1, "the driver submitted %s request(s) instead of 1" % value)
        second = re.findall(
            r"^Gensokyo: block probe: the timeout test: the second read was refused: Stuck, "
            r"the requests submitted: (\d+)$",
            text,
            re.M,
        )
        require(len(second) == 1, "the log holds %d second read lines instead of 1" % len(second))
        for value in second:
            require(
                int(value) == 1,
                "the driver submitted %s request(s) after it stopped instead of 1" % value,
            )
        kept = re.findall(
            r"^Gensokyo: block probe: the timeout test: the kept request is at (0x[0-9a-f]+), "
            r"with (\d+) data byte\(s\) and (\d+) context byte\(s\)$",
            text,
            re.M,
        )
        require(len(kept) == 1, "the log holds %d retention lines instead of 1" % len(kept))
        for _, data, context in kept:
            require(int(data) == SECTOR_SIZE, "the kept request holds %s data bytes" % data)
            require(
                int(context) > int(data),
                "the kept request holds %s context bytes, which is not more than its data" % context,
            )
        # The memory of the request that the device did not complete has to
        # be held by the arena, and the driver has to hold it after the drop.
        held = re.findall(
            r"^Gensokyo: block probe: the timeout test: the arena uses (\d+) of (\d+) page\(s\), "
            r"(\d+) live allocation\(s\), (\d+) failure\(s\)$",
            text,
            re.M,
        )
        require(len(held) == 2, "the log holds %d arena reports instead of 2" % len(held))
        if len(held) == 2:
            require(
                held[0] == held[1],
                "the arena changed over the drop of the driver: %s before, %s after"
                % (held[0], held[1]),
            )
        for used, total, live, faults in held:
            require(int(used) > 2, "the arena holds %s page(s), which is only the queue" % used)
            require(
                int(live) > expected_queue_records,
                "the arena holds %s allocation(s), which is only the queue" % live,
            )
            require(int(faults) == 0, "the arena counted %s failure(s)" % faults)
        heaps = re.findall(
            r"^Gensokyo: block probe: the timeout test: the heap holds (\d+) allocation\(s\) "
            r"and (\d+) free byte\(s\)$",
            text,
            re.M,
        )
        require(len(heaps) == 2, "the log holds %d heap reports instead of 2" % len(heaps))
        if len(heaps) == 2:
            require(
                heaps[0] == heaps[1],
                "the heap changed over the drop of the driver: %s before, %s after"
                % (heaps[0], heaps[1]),
            )
        require(
            "Gensokyo: block probe: the timeout test: the device was opened again: AlreadyClaimed"
            in text,
            "the device of the platform was taken over twice",
        )
    else:
        # The device has to be found, and its capacity has to be the size of
        # the file that was attached.
        expected_location = (
            "Gensokyo: block probe: the block device is at pci "
            if arch == "loongarch64"
            else "Gensokyo: block probe: the block device is at "
        )
        require(
            expected_location in text,
            "the kernel did not find the block device",
        )
        capacity = re.findall(
            r"^Gensokyo: block probe: the capacity is (\d+) sector\(s\)", text, re.M
        )
        require(len(capacity) == 1, "the log holds %d capacity lines instead of 1" % len(capacity))
        sectors_in_file = len(fixture) // SECTOR_SIZE
        for value in capacity:
            require(
                int(value) == sectors_in_file,
                "the device reports %s sectors and the file holds %d" % (value, sectors_in_file),
            )

        # The arena has to be inside the image of the kernel, in the part
        # that the boot reserved.
        arena_line = re.findall(
            r"^Gensokyo: block probe: the arena is at (0x[0-9a-f]+), "
            r"inside the reserved image of the kernel$",
            text,
            re.M,
        )
        require(
            len(arena_line) == 1,
            "the log holds %d arena addresses instead of 1" % len(arena_line),
        )

        # The reads have to be the ones of the probe, in the same order, and
        # every one of them has to hold the bytes of the file.
        require(
            len(reads) == len(EXPECTED_SECTORS),
            "the log holds %d read(s) instead of %d" % (len(reads), len(EXPECTED_SECTORS)),
        )
        for index, (sector, data) in enumerate(reads):
            if index >= len(EXPECTED_SECTORS):
                break
            expected_sector = EXPECTED_SECTORS[index]
            require(
                int(sector) == expected_sector,
                "the read %d is of the sector %s instead of the sector %d"
                % (index, sector, expected_sector),
            )
            require(
                len(data) == SECTOR_SIZE * 2,
                "the read of the sector %s holds %d digits instead of %d"
                % (sector, len(data), SECTOR_SIZE * 2),
            )
            if len(data) != SECTOR_SIZE * 2:
                continue
            start = expected_sector * SECTOR_SIZE
            if start + SECTOR_SIZE > len(fixture):
                failures.append("the sector %d lies outside of the file" % expected_sector)
                continue
            wanted = fixture[start : start + SECTOR_SIZE].hex()
            if data != wanted:
                first = next(
                    (place for place in range(min(len(data), len(wanted))) if data[place] != wanted[place]),
                    0,
                )
                failures.append(
                    "the bytes of the sector %d are not the bytes of the file: they differ at the byte %d"
                    % (expected_sector, first // 2)
                )

        # A sector outside of the device has to be refused before it reaches
        # the device, so the number of the requests does not change.
        refused = re.findall(
            r"^Gensokyo: block probe: the sector (\d+) is out of range: OutOfRange$",
            text,
            re.M,
        )
        require(len(refused) == 1, "the log holds %d refusals instead of 1" % len(refused))
        for value in refused:
            for other in capacity:
                require(
                    int(value) == int(other),
                    "the refused sector %s is not the sector outside of the device" % value,
                )
        counts = re.findall(
            r"^Gensokyo: block probe: the device received (\d+) request\(s\), "
            r"the refused sector reached it none$",
            text,
            re.M,
        )
        require(len(counts) == 1, "the log holds %d request counts instead of 1" % len(counts))
        for value in counts:
            require(
                int(value) == len(EXPECTED_SECTORS),
                "the device received %s request(s) instead of %d" % (value, len(EXPECTED_SECTORS)),
            )

        # Every request was completed, so the driver keeps no request.
        kept = re.findall(
            r"^Gensokyo: block probe: the driver keeps (\d+) byte\(s\) of a request "
            r"that the device did not complete$",
            text,
            re.M,
        )
        require(len(kept) == 1, "the log holds %d retention lines instead of 1" % len(kept))
        for value in kept:
            require(
                int(value) == 0,
                "the driver keeps %s byte(s) of a request although every request was completed" % value,
            )

    # The memory of the arena has to be the same before and after the reads:
    # the memory of the requests is given back to the arena.
    arenas = re.findall(
        r"^Gensokyo: block probe: the arena uses (\d+) of (\d+) page\(s\), "
        r"(\d+) live allocation\(s\), (\d+) failure\(s\)$",
        text,
        re.M,
    )
    if mode == "without-disk":
        # Without a device no queue was taken and no request was built, so
        # the arena is empty and it is reported once.
        require(
            len(arenas) == 1,
            "the log holds %d arena reports instead of 1" % len(arenas),
        )
        for used, total, live, faults in arenas:
            require(int(used) == 0, "the arena holds %s page(s) without a device" % used)
            require(int(live) == 0, "the arena holds %s allocation(s) without a device" % live)
            require(int(faults) == 0, "the arena counted %s failure(s)" % faults)
    elif mode == "timeout":
        # The arena reports of the timeout run are checked above.
        require(
            len(arenas) == 1,
            "the log holds %d plain arena reports instead of 1" % len(arenas),
        )
    else:
        require(len(arenas) == 2, "the log holds %d arena reports instead of 2" % len(arenas))
        if len(arenas) == 2:
            require(
                arenas[0] == arenas[1],
                "the arena changed over the reads: %s before, %s after" % (arenas[0], arenas[1]),
            )
    for used, total, live, faults in arenas:
        require(int(total) == 64, "the arena holds %s pages instead of 64" % total)
        require(int(used) <= int(total), "the arena uses more pages than it holds")
        require(int(faults) == 0, "the arena counted %s failure(s)" % faults)

    if mode == "budget":
        # The driver has to refuse a request that does not fit, and the arena
        # has to be usable again after the leases are given back.
        leases = re.findall(
            r"^Gensokyo: block probe: the budget test: the lease took (\d+) page\(s\) of the arena$",
            text,
            re.M,
        )
        require(len(leases) == 1, "the log holds %d page leases instead of 1" % len(leases))
        refusals = re.findall(
            r"^Gensokyo: block probe: the budget test: (the pages of the arena|the records of the arena) "
            r"are exhausted: the read was refused: NoMemory, the requests submitted: (\d+), "
            r"the buffer was not changed$",
            text,
            re.M,
        )
        require(
            len(refusals) == 2,
            "the log holds %d refusals instead of 2" % len(refusals),
        )
        for kind, submitted in refusals:
            require(
                int(submitted) == 0,
                "the driver submitted %s request(s) although the arena had no room" % submitted,
            )
        kinds = [kind for kind, _ in refusals]
        require(
            kinds == ["the pages of the arena", "the records of the arena"],
            "the refusals are not the two of the test: %s" % kinds,
        )
        records = re.findall(
            r"^Gensokyo: block probe: the budget test: (\d+) lease\(s\) took the records of the arena$",
            text,
            re.M,
        )
        require(len(records) == 1, "the log holds %d record leases instead of 1" % len(records))
        restored = re.findall(
            r"^Gensokyo: block probe: the budget test: the arena came back: (\d+) of (\d+) page\(s\), "
            r"(\d+) live allocation\(s\)$",
            text,
            re.M,
        )
        require(len(restored) == 1, "the log holds %d restorations instead of 1" % len(restored))
        for used, total, live in restored:
            require(
                int(used) == 2 and int(live) == expected_queue_records,
                "the arena came back with %s page(s) and %s allocation(s) instead of 2 and %d"
                % (used, live, expected_queue_records),
            )

    if failures:
        for failure in failures:
            print("FAIL: %s" % failure)
        return 1
    print("PASS: the block probe report of %s shows what the run has to show" % log_path)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except Exception as error:  # noqa: BLE001 - the checker must never crash
        print("FAIL: the checker could not judge the report: %r" % error)
        sys.exit(3)
