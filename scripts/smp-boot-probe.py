#!/usr/bin/env python3
"""Verify one-shot QEMU secondary startup with prebuilt smp-boot kernels."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def check(text, arch, count, exchanges=4):
    """Require independent stacks, complete boot and ordered one-shot replies."""
    assert text.count("Gensokyo: entered Rust") == 1
    assert text.count("Gensokyo: BSS/data checks passed") == 1
    assert "PANIC:" not in text and "Gensokyo: TRAP " not in text
    assert text.count(f"Gensokyo: boot ok (arch={arch})") == 1
    assert text.count("Gensokyo: shutdown") == 1

    def symbol(key):
        value, = re.findall(rf"^{key}\s*= (0x[\da-f]+)$", text, re.M)
        return int(value, 16)

    start, end = symbol("bss_start"), symbol("bss_end")
    assert end <= symbol("boot_stack_bottom") < symbol("boot_stack_top")
    lines = [line for line in text.splitlines() if line.startswith("SMP ")]
    assert len(lines) == 1 + 2 * (count - 1)
    boot_match = re.fullmatch(rf"SMP boot hw=(\d+) count={count} epoch=1", lines[0])
    assert boot_match, lines[0]
    boot = int(boot_match[1])
    assert boot < count
    if arch == "riscv64":
        assert int(re.search(r"Boot HART ID\s*:\s*(\d+)", text)[1]) == boot
    ids = sorted(set(range(count)) - {boot})
    secondary = []
    prev = start
    for i, hw in enumerate(ids, 1):
        match = re.fullmatch(
            rf"SMP parked cpu={i} hw={hw} stack=(0x[\da-f]+)\.\.(0x[\da-f]+) sp=(0x[\da-f]+) epoch=1",
            lines[i],
        )
        assert match, lines[i]
        low, high, sp = (int(v, 16) for v in match.groups())
        assert prev <= low < sp <= high <= end
        assert not low % 4096 and high - low == 16384 and not sp % 16
        secondary.append((low, high))
        prev = high
        assert lines[count - 1 + i] == f"SMP stopped cpu={i} hw={hw} epoch=1"
    irq = [line for line in text.splitlines() if line.startswith("IRQ local ")]
    assert len(irq) == count
    stacks = []
    for i, line in enumerate(irq):
        suffix = f" roundtrips={exchanges}" if i else ""
        record = re.fullmatch(rf"IRQ local cpu={i} top=(0x[0-9a-f]+) ticks=3{suffix}", line)
        assert record, line
        top = int(record[1], 16)
        assert not top % 4096 and start <= top - 32768 and top + 4096 <= end
        if i:
            assert top == stacks[-1][1] + 32768
        stacks.append((top - 32768, top + 4096))
    for lo, hi in secondary:
        assert all(hi <= low or lo >= high for low, high in stacks)
    assert text.index(lines[-1]) < text.index("Gensokyo: boot ok")
    return boot


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--stress", action="store_true", help="verify smp-irq-probe on two and four CPUs")
    args = parser.parse_args()
    if not __debug__ or args.rounds < 1:
        parser.error("enable assertions and select at least one round")
    os.chdir(ROOT)
    Path("logs").mkdir(exist_ok=True)
    dest = Path(tempfile.mkdtemp(dir="logs", prefix="smp-boot."))
    dest.chmod(0o755)  # Allow the host to read logs from a root-run test container.
    print(dest, flush=True)
    for arch, image in [("riscv64", "kernel-rv"), ("loongarch64", "kernel-la")]:
        print(image, hashlib.sha256(Path(image).read_bytes()).hexdigest(), flush=True)
        for n in ((2, 4) if args.stress else (1, 2, 4, 8)):
            boots = []
            for r in range(args.rounds):
                path = dest / f"{arch}-{n}-{r}.log"
                cmd = [f"qemu-system-{arch}", "-machine", "virt", "-accel", "tcg,thread=multi",
                       "-m", "1G", "-nographic", "-no-reboot", "-nic", "none",
                       "-smp", str(n), "-kernel", image]
                if arch == "riscv64":
                    cmd += ["-bios", "default"]
                with path.open("wb") as out:
                    subprocess.run(cmd, stdout=out, stderr=subprocess.STDOUT, timeout=120 if args.stress else 20, check=True)
                boots.append(check(path.read_text(errors="replace"), arch, n, 100000 if args.stress else 4))
            print(arch, n, "PASS", len(boots), "boot IDs", sorted(set(boots)), flush=True)


if __name__ == "__main__":
    main()
