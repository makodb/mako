from copy import deepcopy
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, call, patch

from contract import sources
import bsoncodec
import helper_target
import obligations
import rust_observer as observer
from mongo80 import driver_helpers as model, overload
from mongo80.terms import Violation, check


class RustObserver(unittest.TestCase):
    def test_observer_does_not_rebuild_when_switching_target(self):
        native = sources.CACHE.parent / "mongo-native"
        paths = f"{native}/pcre2-install/lib/pkgconfig:{native}/icu-install/lib/pkgconfig"
        with patch.dict(os.environ, {"PKG_CONFIG_PATH": paths + ":"}):
            self.assertNotIn("PKG_CONFIG_PATH", observer.build_environment(Path("/observer")))
        with patch.dict(os.environ, {"PKG_CONFIG_PATH": paths + ":/other"}):
            self.assertEqual(observer.build_environment(Path("/observer"))["PKG_CONFIG_PATH"], "/other")

    def test_pinned_isolated_build_and_frozen_copy(self):
        root = observer.SOURCE
        spec = tomllib.loads((root / "Cargo.toml").read_text())
        self.assertIn("workspace", spec)
        self.assertEqual(spec["dependencies"]["mongodb"]["version"], "=" + observer.VERSION)
        lock = tomllib.loads((root / "Cargo.lock").read_text())
        self.assertEqual([p["version"] for p in lock["package"] if p["name"] == "mongodb"], [observer.VERSION])
        for package in lock["package"]:
            if package["name"] != "mako-spec-observer":
                self.assertRegex(package["checksum"], "^[0-9a-f]{64}$")

        with tempfile.TemporaryDirectory() as tmp, patch.object(sources, "CACHE", Path(tmp)):
            def build(cmd, *, cwd, check, env):
                self.assertEqual(cmd, ["cargo", "build", "--locked", "--offline"])
                self.assertTrue(check)
                self.assertNotEqual(cwd, root)
                for name in observer.INPUTS:
                    self.assertEqual((cwd / name).read_bytes(), (root / name).read_bytes())
                binary = Path(env["CARGO_TARGET_DIR"]) / "debug/mako-spec-observer"
                binary.parent.mkdir()
                binary.write_bytes(b"executable")

            with patch.object(subprocess, "run", build):
                private = observer.prepare(tmp, offline=True)
            self.assertEqual(private.read_bytes(), b"executable")
            self.assertEqual(private.stat().st_mode & 0o777, 0o500)

    def test_send_only_the_selected_application_request(self):
        vectors = list(model.overload_cases())
        self.assertEqual(len(vectors), 9)
        with patch.object(subprocess, "run") as invoke:
            invoke.return_value.stdout = bsoncodec.encode({"success": True})
            for vector in vectors:
                step, = model.pressure(vector).steps
                req = step.request
                self.assertEqual(observer.invoke(Path("observer"), 1301, req), {"success": True})
                payload = bsoncodec.decode(invoke.call_args.kwargs["input"])
                self.assertEqual(payload, {"port": 1301, "options": vector["options"],
                                           "operation": vector["operation"], "arguments": vector["arguments"],
                                           "database": req["database"], "collection": req["collection"]})
            for port in (None, 0, True, -100, 65536):
                with self.assertRaises(ValueError):
                    observer.invoke(Path("observer"), port, req)
            with self.assertRaises(ValueError):
                observer.invoke(Path("observer"), 1301, {**req, "operation": "runCommand"})
            self.assertEqual(invoke.call_count, 9)
            invoke.return_value.stdout += b"x"
            with self.assertRaises(Violation):
                observer.invoke(Path("observer"), 1301, req)

    def test_failed_observer_still_disables_the_control(self):
        req = model.pressure(next(model.overload_cases())).steps[0].request
        control = Mock()
        with patch.object(helper_target.pool_target, "Control", return_value=control), \
                patch.object(observer, "invoke", side_effect=ValueError("interrupted")):
            with self.assertRaisesRegex(ValueError, "interrupted"):
                helper_target.external(1301, Path("observer"), Mock(), req)
        self.assertEqual(control.enable.call_args_list, [call(True), call(False)])

    def test_credited_sites_and_independent_c_operations(self):
        expected = {model.pressure(v).name for v in model.overload_cases()}
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            name = row.get("publicHelper", {}).get("history")
            if name not in expected:
                continue
            expected.remove(name)
            site, = [s for s in entry["sites"] if "helperHistory" in s]
            self.assertEqual((site["status"], site["helperHistory"]), ("modeled", name))
            self.assertNotEqual(name, row["history"])
            self.assertIn(site["subject"], ("findOne", "dropIndexes", "listIndexNames"))
            fallback = {k: v for k, v in row.items() if k != "publicHelper"}
            self.assertEqual(obligations.disposition(fallback, site)[0], "partial")
        self.assertFalse(expected)

    def test_retry_limit_error_labels_and_callback_pairs(self):
        failure = {"domain": "server", "code": 2, "labels": list(overload.LABELS)}
        for v in model.overload_cases():
            step, = model.pressure(v).steps
            success = v["suite"] == overload.LOOP and not v["options"]
            attempts = 1 if v["options"] else 3
            events = []
            for i in range(attempts):
                request = {"commandName": step.command, "requestId": i + 1}
                events.append({**request, "phase": "started"})
                events.append({**request, "phase": "succeeded"} if success and i == attempts - 1
                              else {**request, "phase": "failed", "error": failure})
            operation = {"events": events, "success": success}
            if success:
                operation["value"] = ["_id_"] if step.command == "listIndexes" else None
            else:
                operation["error"] = failure
            expect = step.expect["operation"]
            check(expect, operation, {})
            for change in ({"requestId": 12}, {"phase": "succeeded"},
                           {"error": {**failure, "labels": [overload.LABELS[0]]}},
                           {"error": {**failure, "code": 3}}):
                changed = deepcopy(operation)
                changed["events"][1].update(change)
                with self.assertRaises(Violation):
                    check(expect, changed, {})
            with self.assertRaises(Violation):
                check(expect, {**operation, "events": events[:-2]}, {})
            if not success:
                with self.assertRaises(Violation):
                    check(expect, {**operation, "error": {**failure, "domain": "client"}}, {})
