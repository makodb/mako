"""Check native discovery, fresh processes, test data and Cargo artifact paths."""
from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import run_native_rust_tests as runner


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
with open("directories", "a") as stream:
    print(os.environ["TMPDIR"], file=stream)
Path(os.environ["TMPDIR"], "database").mkdir()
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
if case == "partial":
    print("private output", file=sys.stderr)
    print("SKIP btrfs FIEMAP checks", file=sys.stderr)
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
        directories = (self.root / "directories").read_text().splitlines()
        self.assertEqual(len(set(directories)), len(cases))
        for name in directories:
            self.assertFalse(Path(name).exists())

    def test_filesystem_skip_is_visible_even_when_the_options_check_passes(self):
        result = self.run_tests(["partial"])
        self.assertEqual(result.returncode, 0, result)
        self.assertIn("PASS suite-abc::partial", result.stdout)
        self.assertIn("suite-abc::partial: SKIP btrfs FIEMAP checks", result.stderr)
        self.assertNotIn("private output", result.stderr)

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

    def test_plan_requires_unfiltered_matching_build(self):
        for args in (("--case", "x"), ("--lib",), ("--test", "suite"), ("--release",)):
            self.assertEqual(self.run_tests(["x"], "--plan", "hooks", *args).returncode, 2)
        wrong = self.run_tests(["x"], "--plan", "hooks")
        self.assertEqual(wrong.returncode, 1)
        self.assertIn("hooks inventory mismatch", wrong.stderr)
        self.assertFalse((self.root / "events").exists())

    def test_filter_cannot_hide_a_required_case(self):
        self.assertEqual(self.run_tests(["ordinary", "hook"]).returncode, 0)
        inventory = self.root / "cases.tsv"
        inventory.write_text(runner.INVENTORY.read_text().splitlines()[0] + "\n"
                             "suite::ordinary\tregular,hooks\tregular\tdisk-sync\t-\t-\n"
                             "suite::hook\thooks\thooks\tdisk-lock\t-\t-\n")
        args = ["runner", "--cargo", str(self.root / "cargo"), "--manifest", "Cargo.toml",
                "--package", "mako-runtime", "--features", "logging,rocksdb-engine,test-hooks",
                "--plan", "hooks", "--require-case", "suite", "ordinary"]
        output, errors = io.StringIO(), io.StringIO()
        with patch.object(runner, "INVENTORY", inventory), patch.object(sys, "argv", args), \
                redirect_stdout(output), redirect_stderr(errors):
            self.assertEqual(runner.main(), 1)
        self.assertEqual(output.getvalue().splitlines(), ["PASS suite-abc::hook"])
        self.assertIn("required case not found: suite::ordinary", errors.getvalue())

    def test_explicit_release_selection_still_runs_debug_only_case(self):
        key = next(key for key, p in runner.read_inventory(runner.INVENTORY).items()
                   if "release" in p.available - p.run and p.storage == "tmpfs")
        target, name = key.split("::", 1)
        with patch.dict(os.environ, MAKO_TEST_TMPDIR=str(self.root / "missing")):
            result = self.run_tests([name], "--release", "--case", name, target=target)
        self.assertEqual(result.returncode, 0, result)
        self.assertIn(f"PASS {target}-abc::{name}", result.stdout)
        self.assertIn("using disk", result.stderr)
        self.assertIn("fallback=1", result.stderr)


class NativeInventory(unittest.TestCase):
    def test_each_gate_preserves_its_union(self):
        policies = runner.read_inventory(runner.INVENTORY)
        for first, second in (("debug", "release"), ("regular", "hooks")):
            gate = {first, second}
            before = {k for k, p in policies.items() if p.available & gate}
            after = {k for k, p in policies.items() if p.run & gate}
            self.assertTrue(before)
            self.assertEqual(before, after)
        for target, name in runner.SERIAL:
            policy = policies[f"{target}::{name}"]
            if "release" in policy.available:
                self.assertIn("release", policy.run)

    def test_check_discovery_before_filtering(self):
        a, b, c = [runner.Case("test", ".", "suite", name) for name in ("a", "b", "c")]
        policies = {a.key: runner.Policy({"debug", "release"}, {"debug"}, "tmpfs"),
                    b.key: runner.Policy({"debug", "release"}, {"debug", "release"}, "disk-lock")}
        self.assertEqual(runner.select_plan([a, b], policies, "release"), [b])
        for cases in ([b], [a, b, c], [a, a, b]):
            with self.assertRaisesRegex(ValueError, "inventory mismatch"):
                runner.select_plan(cases, policies, "release")

    def test_reject_unknown_storage_missing_reasons_and_dropped_cases(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cases.tsv"
            header = runner.INVENTORY.read_text().splitlines()[0] + "\n"
            valid = "suite::a\tdebug,release\tdebug\ttmpfs\t-\t-\n"
            for row in ("debug,release\tdebug,release\ttmpfs\t-\t-",
                        "regular,hooks\tregular,hooks\ttmpfs\t-\t-",
                        "regular,hooks\thooks\ttmpfs\t-\t-",
                        "debug,hooks\tdebug\ttmpfs\t-\t-",
                        "debug\tdebug,release\ttmpfs\ttimer\t-",
                        "debug\tdebug\tdsik\t-\t-"):
                path.write_text(header + "suite::a\t" + row + "\n")
                with self.assertRaises(ValueError):
                    runner.read_inventory(path)
            path.write_text(header + valid + valid)
            with self.assertRaises(ValueError):
                runner.read_inventory(path)


class NativeTestData(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.ram = Path(temp.name) / "ram"
        self.disk = Path(temp.name) / "disk"
        self.ram.mkdir()
        self.disk.mkdir()
        self.env = {"MAKO_TEST_TMPDIR": str(self.ram), "TMPDIR": str(self.disk),
                    "MAKO_TEST_TMPFS_MIB": "1024"}
        self.a, self.b, self.c = [runner.Case("test", ".", "suite", name) for name in ("a", "b", "c")]
        self.policies = {case.key: runner.Policy({"debug"}, {"debug"}, storage)
                         for case, storage in [(self.a, "tmpfs"), (self.b, "tmpfs"), (self.c, "disk-lock")]}
        fs = patch.object(runner, "filesystem", side_effect=lambda p: "tmpfs" if p == self.ram else "btrfs")
        fs.start()
        self.addCleanup(fs.stop)
        self.space = SimpleNamespace(f_bavail=4096, f_frsize=runner.MIB)
        stat = patch.object(os, "statvfs", return_value=self.space)
        stat.start()
        self.addCleanup(stat.stop)

    def test_recheck_free_space_and_preserve_disk_cases(self):
        with runner.TestData(self.env, self.policies) as data:
            self.assertEqual(Path(data.start(self.a)).parent, data.ram)
            self.space.f_bavail = 600
            self.assertEqual(Path(data.start(self.b)).parent, self.disk)
            data.finish(self.b)
            self.space.f_bavail = 4096
            self.assertEqual(Path(data.start(self.b)).parent, data.ram)
            self.assertEqual(Path(data.start(self.c)).parent, self.disk)
            self.assertEqual(data.peak_reserved, 1024 * runner.MIB)
            self.assertEqual(data.counts["fallback"], 1)
        self.assertEqual(list(self.ram.iterdir()) + list(self.disk.iterdir()), [])

    def test_shared_budget_is_released_only_after_cleanup(self):
        self.env["MAKO_TEST_TMPFS_MIB"] = "512"
        with runner.TestData(self.env, self.policies) as data:
            db = Path(data.start(self.a)) / "db"
            db.write_bytes(b"x" * 8192)
            os.link(db, db.with_suffix(".link"))
            data.sample()
            self.assertGreater(data.peak, 0)
            self.assertEqual(data.peak, db.stat().st_blocks * 512)
            self.assertEqual(Path(data.start(self.b)).parent, self.disk)
            with runner.TestData(self.env, self.policies) as other:
                self.assertEqual(Path(other.start(self.a)).parent, self.disk)
            self.assertTrue(db.exists())
            data.finish(self.a)
            self.assertFalse(db.exists())
            self.assertEqual(Path(data.start(self.a)).parent, data.ram)
        self.assertEqual(list(self.ram.iterdir()) + list(self.disk.iterdir()), [])

    def test_failure_saves_diagnostics_only(self):
        with runner.TestData(self.env, self.policies) as data:
            directory = Path(data.start(self.a))
            (directory / "node.log").write_text("diagnostic")
            (directory / "000009.log").write_text("WAL")
            (directory / "db.sst").write_text("data")
            (directory / "link.log").symlink_to(directory / "db.sst")
            data.finish(self.a, failed=True)
            self.assertFalse(directory.exists())
        saved, = self.disk.iterdir()
        self.assertEqual(list(saved.iterdir()), [saved / "node.log"])
        self.assertEqual((saved / "node.log").read_text(), "diagnostic")

    def test_diagnostic_failure_cannot_strand_another_database(self):
        with patch.object(runner.shutil, "copy2", side_effect=OSError("disk full")), \
                self.assertRaisesRegex(OSError, "disk full"):
            with runner.TestData(self.env, self.policies) as data:
                first = Path(data.start(self.a))
                (first / "db.sst").touch()
                second = Path(data.start(self.b))
                (second / "node.log").touch()
        self.assertFalse(first.exists() or second.exists())
        self.assertEqual(list(self.ram.iterdir()), [])

    def test_sampled_overrun_is_a_failure(self):
        with self.assertRaisesRegex(RuntimeError, "exceeded"):
            with runner.TestData(self.env, self.policies) as data:
                data.start(self.a)
                with patch.object(runner, "allocated_bytes", return_value=data.limit + 1):
                    data.sample()
        self.assertEqual(list(self.ram.iterdir()), [])

    def test_zero_and_small_limits_never_run_large_cases_in_memory(self):
        self.policies[self.a.key] = runner.Policy({"debug"}, {"debug"}, "large")
        for limit in ("0", "1024"):
            with runner.TestData(dict(self.env, MAKO_TEST_TMPFS_MIB=limit), self.policies) as data:
                self.assertEqual(Path(data.start(self.a)).parent, self.disk)
                self.assertEqual(data.counts["fallback"], 1)
                self.assertEqual(data.peak_reserved, 0)
        self.assertEqual(list(self.ram.iterdir()) + list(self.disk.iterdir()), [])

    def test_replicated_databases_charge_all_their_preallocated_journals(self):
        # This fixture allocates over 750 MiB even with tiny records.
        group = runner.Case("test", ".", "group",
                            "replica_installs_every_database_and_keeps_its_own_journal_on_failover")
        self.policies[group.key] = runner.read_inventory(runner.INVENTORY)[group.key]
        with runner.TestData(dict(self.env, MAKO_TEST_TMPFS_MIB="2048"), self.policies) as data:
            self.assertEqual(Path(data.start(group)).parent, data.ram)
            self.assertEqual(data.reserved, 1536 * runner.MIB)
            self.assertEqual(Path(data.start(self.a)).parent, data.ram)
            self.assertEqual(Path(data.start(self.b)).parent, self.disk)
            self.assertEqual(data.peak_reserved, 2048 * runner.MIB)
            data.finish(group)
            self.assertEqual(data.reserved, 512 * runner.MIB)

    def test_missing_disk_cannot_turn_a_durability_test_into_a_ram_test(self):
        with patch.object(runner, "filesystem", return_value="tmpfs"):
            with self.assertRaisesRegex(ValueError, "writable disk"):
                runner.TestData(self.env, self.policies)

    def test_invalid_limit_and_explicit_disk(self):
        for invalid in ("-1", "5723", "invalid"):
            with self.assertRaises(ValueError):
                runner.TestData(dict(self.env, MAKO_TEST_TMPFS_MIB=invalid), self.policies)
        self.env["MAKO_TEST_TMPDIR"] = str(self.disk)
        with runner.TestData(self.env, self.policies) as data:
            self.assertEqual(Path(data.start(self.a)).parent, self.disk)
            self.assertEqual(data.counts["fallback"], 0)
