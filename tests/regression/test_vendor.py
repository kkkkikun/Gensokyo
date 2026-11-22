"""Delivery input restoration must preserve original content and checksums."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("prepare_vendor", Path(__file__).resolve().parents[2] / "scripts/prepare-vendor.py")
vendor = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vendor)


class VendorTests(unittest.TestCase):
    def fixture(self, directory, name=".github/workflow.yml"):
        root = Path(directory)
        crate = root / "vendor/example"
        crate.mkdir(parents=True)
        data = b"original registered metadata\n"
        checksum = hashlib.sha256(data).hexdigest()
        raw = json.dumps({"files": {name: checksum}, "package": "original-package-checksum"}).encode()
        (crate / "cargo-checksum.json").write_bytes(raw)
        backup = root / "config/vendor-hidden/example" / checksum
        backup.parent.mkdir(parents=True)
        backup.write_bytes(data)
        return root, crate, backup, data, raw

    def test_restore_is_exact_and_idempotent(self):
        with tempfile.TemporaryDirectory() as directory:
            root, crate, _, data, raw = self.fixture(directory)
            self.assertEqual(vendor.restore(root), 2)
            self.assertEqual((crate / ".github/workflow.yml").read_bytes(), data)
            self.assertEqual((crate / ".cargo-checksum.json").read_bytes(), raw)
            self.assertEqual(vendor.restore(root), 0)

    def test_corrupted_backup_is_not_published(self):
        with tempfile.TemporaryDirectory() as directory:
            root, crate, backup, _, _ = self.fixture(directory)
            backup.write_bytes(b"wrong bytes")
            with self.assertRaises(ValueError):
                vendor.restore(root)
            self.assertFalse((crate / ".github/workflow.yml").exists())

    def test_conflicting_original_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            root, crate, _, _, _ = self.fixture(directory)
            target = crate / ".github/workflow.yml"
            target.parent.mkdir()
            target.write_bytes(b"existing conflicting content")
            with self.assertRaises(ValueError):
                vendor.restore(root)
            self.assertEqual(target.read_bytes(), b"existing conflicting content")

    def test_parent_path_is_rejected_before_writing(self):
        with tempfile.TemporaryDirectory() as directory:
            root, _, _, _, _ = self.fixture(directory, "../../.outside")
            with self.assertRaises(ValueError):
                vendor.restore(root)
            self.assertFalse((root / ".outside").exists())

    def test_symlink_destination_is_not_followed(self):
        with tempfile.TemporaryDirectory() as directory:
            root, crate, _, _, _ = self.fixture(directory)
            outside = root / "outside"
            outside.mkdir()
            try:
                (crate / ".github").symlink_to(outside, target_is_directory=True)
            except (OSError, NotImplementedError):
                self.skipTest("symlinks unavailable")
            with self.assertRaises(ValueError):
                vendor.restore(root)
            self.assertFalse((outside / "workflow.yml").exists())


if __name__ == "__main__":
    unittest.main()
