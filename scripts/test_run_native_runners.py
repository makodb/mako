"""Cross-package process fixtures must receive Cargo's actual binary artifacts."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parent


class NativeRunnerArtifacts(unittest.TestCase):
    def test_voter_groups_keep_their_random_ids_across_restarts(self):
        spec = importlib.util.spec_from_file_location("example", SCRIPTS.parent / "examples/run_native.py")
        example = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(example)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ids = example.group_ids(root, 3, True)
            self.assertEqual(len(set(ids)), 3)
            self.assertTrue(all(0 < n < 1 << 64 for n in ids))
            self.assertEqual(example.group_ids(root, 3, False), ids)
            with self.assertRaises(FileExistsError):
                example.group_ids(root, 3, True)
            self.assertEqual(example.group_ids(root, 3, False), ids)
            for invalid in [[0, 2, 3], [1, 2, 2], [1, 2], [1, 2, 1 << 64]]:
                (root / "groups.json").write_text(json.dumps(invalid))
                with self.assertRaises(ValueError):
                    example.group_ids(root, 3, False)

    def test_nested_cargo_layout_supplies_executable_to_both_runners(self):
        for runner in ("run_native_rust_tests.py", "ci/run_native_sanitizer_tests.py"):
            with self.subTest(runner=runner), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                spec = importlib.util.spec_from_file_location("runner", SCRIPTS / runner)
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                manager = str(root / "target/debug/build/runtime/hash/out/mako_manager")
                test = str(root / "target/debug/build/api/hash/out/native-tests")
                events = []
                for name, kind, executable, is_test in [
                    ("mako_manager", "bin", manager, False),
                    ("native", "test", test, True),
                ]:
                    events.append(json.dumps({
                        "reason": "compiler-artifact", "executable": executable,
                        "manifest_path": str(root / "crates/api/Cargo.toml"),
                        "target": {"kind": [kind], "name": name},
                        "profile": {"test": is_test},
                    }))
                fake_cargo = root / "cargo"
                fake_cargo.write_text("#!/usr/bin/env python3\nprint(" + repr("\n".join(events)) + ")\n")
                fake_cargo.chmod(0o755)
                Path(test).parent.mkdir(parents=True)
                (root / "crates/api").mkdir(parents=True)
                Path(test).write_text("""#!/usr/bin/env python3
import os, sys
from pathlib import Path
if "--list" in sys.argv:
    print("migration: test")
else:
    Path("called").write_text(sys.argv[0] + "\\n" + os.environ["CARGO_BIN_EXE_mako_manager"])
    print("test result: ok. 1 passed; 0 failed; 0 ignored")
""")
                Path(test).chmod(0o755)
                arguments = ["runner", "--cargo", str(fake_cargo), "--manifest", "Cargo.toml",
                             "--package", "api"]
                if runner.startswith("ci/"):
                    arguments += ["--target", "x86_64-unknown-linux-gnu", "--report",
                                  str(root / "report.json")]
                with patch("sys.argv", arguments), \
                        patch.dict("os.environ", {"CARGO_BIN_EXE_mako_manager": "/stale/manager"}):
                    self.assertEqual(module.main(), 0)
                self.assertEqual((root / "crates/api/called").read_text().splitlines(), [test, manager])


class NativeRunnerCases(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def run_tests(self, cases, *args, target="suite", kind="test"):
        # A real process per invocation, with a barrier for proving overlap.
        test = self.root / f"{target}-abc"
        test.write_text("""#!/usr/bin/env python3
from pathlib import Path
import os, subprocess, sys, time

if "--list" in sys.argv:
    for case in """ + repr(cases) + """:
        print(case + ": test")
    sys.exit(0)
case = sys.argv[1]
assert sys.argv[2:] == ["--exact", "--include-ignored", "--test-threads=1"]
if "MAKO_REQUIRE_PRODUCTION" in os.environ:
    assert os.getpgrp() == os.getpgid(os.getppid())
with open("events", "a") as stream:
    print(case, "start", os.getpid(), file=stream)
if case.startswith("pair"):
    Path(case).touch()
    limit = time.monotonic() + 2
    while not all(Path(other).exists() for other in ("pair1", "pair2")):
        assert time.monotonic() < limit, "second worker did not start"
        time.sleep(0.01)
    time.sleep(0.1)
if case in ("broken", "stalled", "overlap"):
    Path(case).touch()
    limit = time.monotonic() + 2
    while not all(Path(other).exists() for other in ("broken", "stalled", "overlap")):
        assert time.monotonic() < limit, "cases did not overlap"
        time.sleep(0.01)
    print("stdout " + case, flush=True)
    print("stderr " + case, file=sys.stderr, flush=True)
if case == "broken":
    sys.exit(7)
if case == "stalled":
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
    Path("child").write_text(str(child.pid))
    time.sleep(30)
with open("events", "a") as stream:
    print(case, "end", os.getpid(), file=stream)
if case == "absent":
    print("test result: ok. 1 passed; 0 failed; 0 ignored")  # nested fixture
count = {"absent": 0, "multiple": 11}.get(case, 1)
print(f"test result: ok. {count} passed; 0 failed; 0 ignored")
""")
        test.chmod(0o755)
        cargo = self.root / "cargo"
        event = {"reason": "compiler-artifact", "executable": str(test),
                 "manifest_path": str(self.root / "Cargo.toml"), "profile": {"test": True},
                 "target": {"kind": [kind], "name": target}}
        cargo.write_text("#!/usr/bin/env python3\nprint(" + repr(json.dumps(event)) + ")\n")
        cargo.chmod(0o755)
        return subprocess.run([sys.executable, SCRIPTS / "run_native_rust_tests.py",
                               "--cargo", cargo, "--manifest", "Cargo.toml", "--package", "mako-runtime",
                               "--features", "logging,rocksdb-engine,test-hooks", *args],
                              text=True, capture_output=True, timeout=12)

    def test_concurrent_failures_and_missing_selection_are_all_reported(self):
        cases = ["broken", "stalled", "overlap", "absent", "multiple", "after"]
        selection = [arg for name in [*cases, "missing"] for arg in ("--case", name)]
        result = self.run_tests(cases, "--timeout", "3", *selection)
        self.assertEqual(result.returncode, 1, result)
        self.assertCountEqual(result.stdout.splitlines(),
                              ["PASS suite-abc::overlap", "PASS suite-abc::after"])
        for case in ("broken", "stalled"):
            self.assertIn(f"stdout {case}\nstderr {case}", result.stderr)
        self.assertNotIn("stdout overlap", result.stderr)
        self.assertIn("native Rust tests: 2 passed, 5 failures:", result.stderr)
        self.assertIn("  suite-abc::broken: exit 7", result.stderr)
        self.assertIn("  suite-abc::stalled: timed out after 3s", result.stderr)
        self.assertIn("  suite-abc::absent: test did not run", result.stderr)
        self.assertIn("  suite-abc::multiple: test did not run", result.stderr)
        self.assertIn("  requested cases not found: ['missing']", result.stderr)
        pids = [int(line.split()[2]) for line in (self.root / "events").read_text().splitlines()
                if line.split()[1] == "start"]
        self.assertEqual(len(pids), len(cases))
        self.assertEqual(len(set(pids)), len(cases))
        for pid in [*pids, int((self.root / "child").read_text())]:
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)

    def test_required_case_does_not_filter_or_repeat(self):
        result = self.run_tests(["x", "y"], "--require-case", "suite", "x")
        self.assertEqual(result.returncode, 0, result)
        self.assertCountEqual(result.stdout.splitlines(), ["PASS suite-abc::x", "PASS suite-abc::y",
                                                          "native Rust tests: 2 passed in fresh processes"])
        wrong = self.run_tests(["x", "y"], "--require-case", "other", "x")
        self.assertNotEqual(wrong.returncode, 0)
        self.assertIn("required case not found: other::x", wrong.stderr)
        wrong_kind = self.run_tests(["x"], "--require-case", "suite", "x", kind="lib")
        self.assertNotEqual(wrong_kind.returncode, 0)
        self.assertIn("required case not found: suite::x", wrong_kind.stderr)

    def test_exclusive_case_does_not_overlap_other_processes(self):
        from run_native_rust_tests import SERIAL
        target, name = sorted(SERIAL)[0]
        result = self.run_tests(["first", name, "last"], "--jobs", "2", target=target)
        self.assertEqual(result.returncode, 0, result)
        records = [line.split()[:2] for line in (self.root / "events").read_text().splitlines()]
        self.assertEqual(records[-2:], [[name, "start"], [name, "end"]])
        self.assertCountEqual(records[:-2], [[n, e] for n in ("first", "last") for e in ("start", "end")])

    def test_jobs_bounds_live_processes(self):
        result = self.run_tests(["pair1", "pair2", "queued"], "--jobs", "2")
        self.assertEqual(result.returncode, 0, result)
        records = [line.split()[:2] for line in (self.root / "events").read_text().splitlines()]
        self.assertCountEqual(records[:2], [["pair1", "start"], ["pair2", "start"]])
        self.assertEqual(records[2][1], "end")
        self.assertIn(["queued", "end"], records)

    def test_production_qualification_keeps_its_process_group(self):
        with patch.dict(os.environ, MAKO_REQUIRE_PRODUCTION="1"):
            result = self.run_tests(["one", "two"], "--release")
        self.assertEqual(result.returncode, 0, result)
        records = [line.split()[:2] for line in (self.root / "events").read_text().splitlines()]
        self.assertEqual(records, [[n, e] for n in ("one", "two") for e in ("start", "end")])

    def test_rejects_empty_and_invalid_jobs(self):
        empty = self.run_tests([])
        self.assertNotEqual(empty.returncode, 0)
        self.assertIn("no runnable native tests", empty.stderr)
        for jobs in ("0", "-1"):
            self.assertEqual(self.run_tests(["x"], "--jobs", jobs).returncode, 2)
