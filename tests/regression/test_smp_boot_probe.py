"""Exercise failure checks in the serial verifier without needing QEMU."""
from pathlib import Path
import runpy
import unittest

check = runpy.run_path(str(Path(__file__).resolve().parents[2] / "scripts/smp-boot-probe.py"))["check"]

LOG = """Boot HART ID : 1
Gensokyo: entered Rust (arch=riscv64)
Gensokyo: BSS/data checks passed
bss_start = 0x10000
bss_end = 0x40000
boot_stack_bottom = 0x41000
boot_stack_top = 0x81000
SMP boot hw=1 count=2 epoch=1
IRQ local cpu=0 top=0x20000 ticks=3
IRQ local cpu=1 top=0x29000 ticks=3 roundtrips=4
SMP parked cpu=1 hw=0 stack=0x10000..0x14000 sp=0x13ff0 epoch=1
SMP stopped cpu=1 hw=0 epoch=1
Gensokyo: boot ok (arch=riscv64)
Gensokyo: shutdown
"""


class InterruptEvidence(unittest.TestCase):
    def test_nonzero_boot_and_stress(self):
        self.assertEqual(check(LOG, "riscv64", 2), 1)
        stress = LOG.replace("roundtrips=4", "roundtrips=100000")
        self.assertEqual(check(stress, "riscv64", 2, 100000), 1)
        with self.assertRaises(AssertionError):
            check(LOG, "riscv64", 2, 100000)

    def test_bad_stack_and_handshake(self):
        for old, new in (
            ("0x29000", "0x20000"),
            ("0x10000..0x14000 sp=0x13ff0", "0x18000..0x1c000 sp=0x1bff0"),
            ("0x13ff0", "0x13ff1"),
            ("ticks=3", "ticks=0"),
            ("SMP stopped", "missing"),
            ("HART ID : 1", "HART ID : 0"),
            ("epoch=1", "epoch=2"),
        ):
            with self.subTest(new=new), self.assertRaises(AssertionError):
                check(LOG.replace(old, new), "riscv64", 2)
