from pathlib import Path
import tempfile
import unittest

from check_test_inventory import check


class TestInventory(unittest.TestCase):
    def test_removed_test_is_rejected_and_moved_test_can_be_registered(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            inventory = root / "scripts/ci"
            inventory.mkdir(parents=True)
            (inventory / "native-adapter-quarantine-tests.txt").write_text("")
            path = inventory / "rust_sto_quarantine_tests.txt"
            path.write_text("adapter|lib|old_module::retained_lock\n")
            with self.assertRaisesRegex(ValueError, "missing quarantine test source"):
                check(root)
            source = root / "crates/adapter/tests/native.rs"
            source.parent.mkdir(parents=True)
            source.write_text("#[test]\nfn retained_lock() {}\n")
            path.write_text("adapter|native|retained_lock\n")
            check(root)
            path.write_text("adapter|native|retained_lock_prefix\n")
            with self.assertRaisesRegex(ValueError, "missing quarantine test source"):
                check(root)

    def test_checked_in_inventories(self):
        check(Path(__file__).resolve().parents[2])
