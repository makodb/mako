from pathlib import Path
import tempfile
import unittest

import contract
import targets


class HarnessDigestTests(unittest.TestCase):
    def test_restarts_use_the_same_executable_after_another_build(self):
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as dest:
            source = Path(root) / "memory"
            source.write_bytes(b"initial build")
            first = targets.binary_id(source)
            snapshot = targets.freeze_executable(source, Path(dest))
            source.write_bytes(b"later build")
            self.assertEqual(snapshot.name, source.name)
            self.assertEqual(snapshot.stat().st_mode & 0o777, 0o500)
            self.assertEqual(targets.binary_id(snapshot), first)
            with self.assertRaises(FileExistsError):
                targets.freeze_executable(source, Path(dest))

    def test_portable_harness_digest_tracks_the_runner_and_driver(self):
        with tempfile.TemporaryDirectory() as tmp:
            def populate(name):
                root = Path(tmp) / name
                home = root / "tests/mongodb/contract"
                home.mkdir(parents=True)
                (home / "rust-observer/src").mkdir(parents=True)
                (root / "scripts").mkdir()
                for path in ("run.py", "driver.c", "adapter.h", "test_case.py", "rust_units.txt", "../reference.json",
                             "rust-observer/Cargo.toml", "rust-observer/Cargo.lock", "rust-observer/src/main.rs",
                             "../../../scripts/mongodb_in_container.sh", "../../../scripts/test_mongodb.sh"):
                    (home / path).write_text(path)
                return home

            first = populate("a")
            other = populate("b")
            expected = contract.harness_id(first)
            self.assertEqual(contract.harness_id(other), expected)
            (first / "output.log").write_text("runtime output")
            self.assertEqual(contract.harness_id(first), expected)
            for item in [*first.rglob("*"), first.parent / "reference.json", *first.parents[2].glob("scripts/*.sh")]:
                if item.is_file() and item.suffix != ".log":
                    initial = item.read_bytes()
                    item.write_bytes(initial + b"\n")
                    self.assertNotEqual(contract.harness_id(first), expected)
                    item.write_bytes(initial)
            (first / "adapter.h").rename(first / "renamed.h")
            self.assertNotEqual(contract.harness_id(first), expected)
