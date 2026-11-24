import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("resource_accounting", Path(__file__).parents[2] / "scripts/resource_accounting.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
ACTIVE = "Gensokyo: root namespace active: additive RAM, lower files readonly\n"
AUDIT = "Gensokyo: root namespace released: heap=HeapStats { free: 32 }->HeapStats { free: 32 } balanced=true\n"


class NamespaceAccountingTests(unittest.TestCase):
    def test_legacy_log_does_not_enable_deferred_accounting(self):
        self.assertFalse(module.namespace_heap_verified("ordinary serial log\n"))

    def test_only_one_matching_final_audit_per_owner_is_accepted(self):
        self.assertTrue(module.namespace_heap_verified(ACTIVE + AUDIT))
        for text in (ACTIVE, ACTIVE + AUDIT + AUDIT, ACTIVE + ACTIVE + AUDIT, AUDIT + ACTIVE,
                     ACTIVE + AUDIT.replace("free: 32 } balanced", "free: 16 } balanced"),
                     ACTIVE + AUDIT.replace("balanced=true", "balanced=false")):
            with self.subTest(text=text), self.assertRaises(AssertionError):
                module.namespace_heap_verified(text)
