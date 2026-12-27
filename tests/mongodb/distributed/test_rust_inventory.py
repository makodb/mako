"""Synthetic coverage checks for Rust libtest discovery and unified test selection."""

from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest

import rust_inventory


def example(*descriptions):
    return json.dumps({
        "schemaVersion": "1.4",
        "runOnRequirements": [{"topologies": ["sharded"]}],
        "tests": [{"description": text, "operations": [{"name": "find"}]} for text in descriptions],
    }).encode()


class RustInventory(unittest.TestCase):
    def test_runtime_requirements_and_order_stay_with_driver(self):
        raw = example("commit", "commit with write concern")
        record = rust_inventory.classify(Path("transactions/unified/commit.json"), raw)
        self.assertIsNone(record["reason"])
        self.assertEqual(record["runner"], "test::spec::transactions::run_unified_base_api")
        self.assertEqual(record["sha256"], sha256(raw).hexdigest())
        self.assertEqual(record["cases"], [
            {"index": 0, "description": "commit", "operations": 1},
            {"index": 1, "description": "commit with write concern", "operations": 1},
        ])

    def test_exclusions_preserve_case_counts(self):
        raw = example("download")
        for name in ("gridfs/download.json", "retryable-reads/unified/gridfs-download.json",
                     "read-write-concern/write-concern-errors/gridfs.json"):
            record = rust_inventory.classify(Path(name), raw)
            self.assertEqual(record["reason"], rust_inventory.GRIDFS)
            self.assertEqual(len(record["cases"]), 1)
        self.assertIsNone(rust_inventory.classify(Path("retryable-reads/unified/find.json"), raw)["reason"])
        for name in ("testdata/keys/key.json", "unified-test-format/invalid/test.json", "uri-options/read.json"):
            record = rust_inventory.classify(Path(name), b"{}")
            self.assertTrue(record["reason"])
            self.assertEqual(record["cases"], [])

    def test_missing_or_ambiguous_input_fails(self):
        for raw in (example(), example("find", "Find"), example("write\npass"), b"{}"):
            with self.assertRaises(ValueError):
                rust_inventory.classify(Path("crud/unified/find.json"), raw)
        with self.assertRaises(ValueError):
            rust_inventory.classify(Path("new-suite/find.json"), example("find"))
        with tempfile.TemporaryDirectory() as empty:
            with self.assertRaises(ValueError):
                rust_inventory.inventory(Path(empty))

    def test_libtest_names_must_match_exactly_once(self):
        files = [rust_inventory.classify(Path(name), example("find")) for name in
                 ("crud/unified/find.json", "crud/unified/findOne.json", "auth/unified/oidc.json")]
        line = "test::spec::crud::run_unified: test\n"
        rust_inventory.check_runners(files, line)
        for listing in ("", "prefix_" + line, line * 2, line.replace(": test", ": benchmark")):
            with self.assertRaises(ValueError):
                rust_inventory.check_runners(files, listing)


if __name__ == "__main__":
    unittest.main()
