from pathlib import Path
import tempfile
import unittest

import contract


class HarnessDigestTests(unittest.TestCase):
    def test_portable_harness_digest_tracks_the_runner_and_driver(self):
        with tempfile.TemporaryDirectory() as tmp:
            def populate(name):
                root = Path(tmp) / name
                home = root / "tests/mongodb/contract"
                home.mkdir(parents=True)
                (root / "scripts").mkdir()
                for path in ("run.py", "driver.c", "adapter.h", "test_case.py", "../reference.json",
                             "../../../scripts/mongodb_in_container.sh", "../../../scripts/test_mongodb.sh"):
                    (home / path).write_text(path)
                return home

            first = populate("a")
            other = populate("b")
            expected = contract.harness_id(first)
            self.assertEqual(contract.harness_id(other), expected)
            (first / "output.log").write_text("runtime output")
            self.assertEqual(contract.harness_id(first), expected)
            for item in [*first.iterdir(), first.parent / "reference.json", *first.parents[2].glob("scripts/*.sh")]:
                if item.suffix != ".log":
                    initial = item.read_bytes()
                    item.write_bytes(initial + b"\n")
                    self.assertNotEqual(contract.harness_id(first), expected)
                    item.write_bytes(initial)
            (first / "adapter.h").rename(first / "renamed.h")
            self.assertNotEqual(contract.harness_id(first), expected)
