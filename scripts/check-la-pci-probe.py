#!/usr/bin/env python3
"""Validate LoongArch64 PCIe discovery (`virtio-probe`) and VirtIO-PCI probe logs.

Usage:
  check-la-pci-probe.py <log> <without-disk|with-disk|contest-devices|block-location|multi-disk>
  check-la-pci-probe.py --selftest
"""

import re
import sys
from pathlib import Path

HOST_RE = re.compile(
    r"^Gensokyo: virtio probe: pci host "
    r"ecam=(0x[0-9a-f]+)->(0x[0-9a-f]+) size=(0x[0-9a-f]+) "
    r"bus=(\d+)\.\.=(\d+) mmio32=(0x[0-9a-f]+) size=(0x[0-9a-f]+) "
    r"dma_coherent=([01])$",
    re.M,
)

FUNC_RE = re.compile(
    r"^Gensokyo: virtio probe: pci (\d\d):(\d\d)\.(\d) "
    r"vendor=(0x[0-9a-f]+) device=(0x[0-9a-f]+) class=(0x[0-9a-f]+) "
    r"header=(0x[0-9a-f]+) virtio=(\w+) caps=(\d+)$",
    re.M,
)

CAPS_RE = re.compile(
    r"^Gensokyo: virtio probe: pci (\d\d):(\d\d)\.(\d) caps "
    r"common=bar(\d+)\+0x[0-9a-f]+/0x[0-9a-f]+ "
    r"notify=bar(\d+)\+0x[0-9a-f]+/0x[0-9a-f]+\(\*\d+\) "
    r"isr=bar(\d+)\+0x[0-9a-f]+/0x[0-9a-f]+ "
    r"device=bar(\d+)\+0x[0-9a-f]+/0x[0-9a-f]+$",
    re.M,
)

SUMMARY_RE = re.compile(
    r"^Gensokyo: virtio probe: (\d+) pci function\(s\) found, (\d+) block device\(s\)$",
    re.M,
)

BLOCK_LOC_RE = re.compile(
    r"^Gensokyo: block probe: the block device is at "
    r"pci 00:(\d\d)\.(\d) \(bar(\d+)=(0x[0-9a-f]+) size=(0x[0-9a-f]+)\)$",
    re.M,
)


def check_report(text, mode):
    """Return a list of validation failures for a given probe log mode."""
    failures = []

    def require(cond, msg):
        if not cond:
            failures.append(msg)

    if mode == "multi-disk":
        require("Gensokyo: boot ok" not in text, "multi-disk unexpectedly finished boot")
        require(
            "the block probe failed: more than one slot of the platform holds a block device"
            in text
            or "MoreThanOneBlock" in text,
            "multi-disk did not fail with multiple-block refusal",
        )
        require("Gensokyo: block probe: sector 0:" not in text, "multi-disk read sectors")
        return failures

    require("Gensokyo: boot ok (arch=loongarch64)" in text, "boot did not finish for loongarch64")
    require("Gensokyo: PANIC" not in text, "kernel panicked")
    require("Gensokyo: TRAP " not in text, "kernel took a trap")

    if mode == "block-location":
        locs = list(BLOCK_LOC_RE.finditer(text))
        require(len(locs) == 1, f"expected 1 PCI block location line, got {len(locs)}")
        for m in locs:
            bar_pa = int(m.group(4), 16)
            bar_size = int(m.group(5), 16)
            require(
                0x4000_0000 <= bar_pa < 0x8000_0000,
                f"PCI BAR address {bar_pa:#x} outside mmio32 [0x40000000, 0x80000000)",
            )
            require(bar_size >= 0x1000, f"PCI BAR size {bar_size:#x} < 4 KiB")
        return failures

    if mode not in ("without-disk", "with-disk", "contest-devices"):
        return [f"unknown mode: {mode}"]

    hosts = list(HOST_RE.finditer(text))
    require(len(hosts) == 1, f"expected 1 PCI host line, got {len(hosts)}")
    for h in hosts:
        require(int(h.group(1), 16) == 0x2000_0000, f"unexpected ECAM PA {h.group(1)}")
        require(int(h.group(2), 16) == 0xFFFF_FF80_0000_0000, f"unexpected ECAM VA {h.group(2)}")
        require(int(h.group(3), 16) == 0x0800_0000, f"unexpected ECAM size {h.group(3)}")
        require(int(h.group(4)) == 0 and int(h.group(5)) == 127, "unexpected bus range")
        require(int(h.group(6), 16) == 0x4000_0000, f"unexpected mmio32 PA {h.group(6)}")
        require(int(h.group(7), 16) == 0x4000_0000, f"unexpected mmio32 size {h.group(7)}")
        require(h.group(8) == "1", "dma_coherent was not 1")

    funcs = list(FUNC_RE.finditer(text))
    require(len(funcs) >= 1, "no PCI functions discovered on Bus 0")
    has_non_virtio_host = any(m.group(8) == "none" for m in funcs)
    require(has_non_virtio_host, "missing non-VirtIO host bridge on Bus 0")

    caps_bdfs = {(m.group(1), m.group(2), m.group(3)) for m in CAPS_RE.finditer(text)}
    block_bdfs = [
        (m.group(1), m.group(2), m.group(3), int(m.group(4), 16))
        for m in funcs
        if m.group(8) == "block"
    ]
    net_bdfs = [
        (m.group(1), m.group(2), m.group(3), int(m.group(4), 16))
        for m in funcs
        if m.group(8) == "net"
    ]

    summaries = list(SUMMARY_RE.finditer(text))
    require(len(summaries) == 1, f"expected 1 PCI summary line, got {len(summaries)}")
    if summaries:
        s_funcs = int(summaries[0].group(1))
        s_blocks = int(summaries[0].group(2))
        require(s_funcs == len(funcs), f"summary function count {s_funcs} != {len(funcs)}")
        require(
            s_blocks == len(block_bdfs),
            f"summary block count {s_blocks} != {len(block_bdfs)}",
        )

    if mode == "without-disk":
        require(len(block_bdfs) == 0, f"without-disk unexpectedly found block device: {block_bdfs}")
    else:
        require(len(block_bdfs) == 1, f"expected 1 VirtIO block device, got {len(block_bdfs)}")
        for b, d, f, vendor in block_bdfs:
            require(vendor == 0x1AF4, f"unexpected block vendor {vendor:#x}")
            require((b, d, f) in caps_bdfs, f"missing VirtIO caps report for block {b}:{d}.{f}")

    if mode == "contest-devices":
        require(len(net_bdfs) >= 1, "contest-devices missing coexisting virtio-net-pci device")
        for b, d, f, vendor in net_bdfs:
            require(vendor == 0x1AF4, f"unexpected net vendor {vendor:#x}")
            require((b, d, f) in caps_bdfs, f"missing VirtIO caps report for net {b}:{d}.{f}")

    require(
        "Gensokyo: virtio probe: the pci ecam window at 0xffffff8000000000 (phys 0x20000000) "
        "stays outside the user mode" in text,
        "missing PGDH ECAM U=0 isolation check",
    )
    require(
        "Gensokyo: virtio probe: a user page at 0xffffff8000000000 was refused: OutOfRange" in text,
        "missing high-half ECAM user map refusal",
    )
    require(
        "Gensokyo: virtio probe: low user address 0x20000000 stays unmapped in PGDL" in text,
        "missing PGDL low-half free verification",
    )
    require(
        re.search(r"^Gensokyo: virtio probe: the user space gave its frames back: \d+ free frames$", text, re.M)
        is not None,
        "missing frame-recycle confirmation",
    )
    return failures


def run_selftest():
    base = "\n".join(
        [
            "Gensokyo: virtio probe: pci host ecam=0x20000000->0xffffff8000000000 size=0x8000000 bus=0..=127 mmio32=0x40000000 size=0x40000000 dma_coherent=1",
            "Gensokyo: virtio probe: pci 00:00.0 vendor=0x1b36 device=0x0008 class=0x060000 header=0x00 virtio=none caps=0",
            "Gensokyo: virtio probe: pci 00:01.0 vendor=0x1af4 device=0x1001 class=0x010000 header=0x00 virtio=block caps=5",
            "Gensokyo: virtio probe: pci 00:01.0 caps common=bar4+0x0/0x38 notify=bar4+0x3000/0x1000(*4) isr=bar4+0x1000/0x4 device=bar4+0x2000/0x60",
            "Gensokyo: virtio probe: pci 00:02.0 vendor=0x1af4 device=0x1000 class=0x020000 header=0x00 virtio=net caps=5",
            "Gensokyo: virtio probe: pci 00:02.0 caps common=bar4+0x0/0x38 notify=bar4+0x3000/0x1000(*4) isr=bar4+0x1000/0x4 device=bar4+0x2000/0x10",
            "Gensokyo: virtio probe: 3 pci function(s) found, 1 block device(s)",
            "Gensokyo: virtio probe: the pci ecam window at 0xffffff8000000000 (phys 0x20000000) stays outside the user mode",
            "Gensokyo: virtio probe: a user page at 0xffffff8000000000 was refused: OutOfRange",
            "Gensokyo: virtio probe: low user address 0x20000000 stays unmapped in PGDL",
            "Gensokyo: virtio probe: the user space gave its frames back: 1234 free frames",
            "Gensokyo: boot ok (arch=loongarch64)",
        ]
    )
    assert not check_report(base, "contest-devices"), "valid contest-devices rejected"
    assert not check_report(base, "with-disk"), "valid with-disk rejected"
    assert check_report(base.replace("0x20000000 stays unmapped in PGDL", "wrong"), "with-disk"), "missed PGDL check"
    assert check_report(base + "\nGensokyo: PANIC: boom", "with-disk"), "missed PANIC"
    assert check_report(base.replace("virtio=net", "virtio=other"), "contest-devices"), "missed net device"

    no_disk = "\n".join(
        [
            "Gensokyo: virtio probe: pci host ecam=0x20000000->0xffffff8000000000 size=0x8000000 bus=0..=127 mmio32=0x40000000 size=0x40000000 dma_coherent=1",
            "Gensokyo: virtio probe: pci 00:00.0 vendor=0x1b36 device=0x0008 class=0x060000 header=0x00 virtio=none caps=0",
            "Gensokyo: virtio probe: 1 pci function(s) found, 0 block device(s)",
            "Gensokyo: virtio probe: the pci ecam window at 0xffffff8000000000 (phys 0x20000000) stays outside the user mode",
            "Gensokyo: virtio probe: a user page at 0xffffff8000000000 was refused: OutOfRange",
            "Gensokyo: virtio probe: low user address 0x20000000 stays unmapped in PGDL",
            "Gensokyo: virtio probe: the user space gave its frames back: 1234 free frames",
            "Gensokyo: boot ok (arch=loongarch64)",
        ]
    )
    assert not check_report(no_disk, "without-disk"), "valid without-disk rejected"
    assert check_report(base, "without-disk"), "block device accepted in without-disk mode"

    loc = (
        "Gensokyo: block probe: the block device is at pci 00:01.0 (bar4=0x40000000 size=0x4000)\n"
        "Gensokyo: boot ok (arch=loongarch64)\n"
    )
    assert not check_report(loc, "block-location"), "valid block location rejected"
    assert check_report(loc.replace("0x40000000", "0x20000000"), "block-location"), "accepted non-mmio32 BAR"
    assert not check_report(
        "Gensokyo: PANIC: the block probe failed: more than one slot of the platform holds a block device\n",
        "multi-disk",
    )
    assert check_report(
        "Gensokyo: PANIC: more than one slot of the platform holds a block device\nGensokyo: boot ok (arch=loongarch64)\n",
        "multi-disk",
    )
    print("SELFTEST PASS: check-la-pci-probe.py")


def main(argv):
    if len(argv) == 2 and argv[1] == "--selftest":
        run_selftest()
        return 0
    if len(argv) != 3:
        print(
            "Usage: check-la-pci-probe.py <log> "
            "<without-disk|with-disk|contest-devices|block-location|multi-disk>"
        )
        return 2
    log_path = Path(argv[1])
    mode = argv[2]
    text = log_path.read_text(errors="replace")
    failures = check_report(text, mode)
    if failures:
        for item in failures:
            print("FAIL: %s" % item)
        return 1
    print("PASS: LA PCI check (%s) %s" % (mode, log_path))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
