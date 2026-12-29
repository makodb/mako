"""Cross-package process fixtures must receive Cargo's actual binary artifacts."""
import importlib.util
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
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
                arguments = ["runner", "--cargo", "cargo", "--manifest", "Cargo.toml",
                             "--package", "api"]
                if runner.startswith("ci/"):
                    arguments += ["--target", "x86_64-unknown-linux-gnu", "--report",
                                  str(root / "report.json")]
                results = [
                    SimpleNamespace(returncode=0, stdout="\n".join(events)),
                    SimpleNamespace(returncode=0, stdout="1 passed; 0 failed; 0 ignored", stderr=""),
                ]
                with patch("sys.argv", arguments), \
                        patch.object(module.subprocess, "run", side_effect=results) as run, \
                        patch.object(module.subprocess, "check_output", return_value="migration: test\n"), \
                        patch.dict("os.environ", {"CARGO_BIN_EXE_mako_manager": "/stale/manager"}):
                    self.assertEqual(module.main(), 0)
                command = run.call_args
                self.assertEqual(command.args[0][0], test)
                self.assertEqual(command.kwargs["env"]["CARGO_BIN_EXE_mako_manager"], manager)
