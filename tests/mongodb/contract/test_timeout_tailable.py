from io import BytesIO
import json
from pathlib import Path
import tarfile
import tempfile
import unittest

from mongo80 import timeout_tailable as model
from mongo80.terms import Violation, check
import node_observer
import timeout_tailable_target as target
import wire


class TailableDeadlineTests(unittest.TestCase):
    def test_literal_and_capped_setup(self):
        self.assertEqual(len(model.histories()), 9)
        for profile in model.PROFILES:
            raw = model.history(profile, "ordinary")
            capped = model.history(profile, "capped")
            step, = raw.steps
            with_cap, = capped.steps
            self.assertNotIn("create", step.request)
            self.assertEqual(with_cap.request, dict(step.request, mode="capped",
                                                    create={"capped": True, "size": 1048576}))
            self.assertEqual(step.expect, with_cap.expect)
            self.assertEqual(step.request["install"]["data"]["blockTimeMS"], 15)
            self.assertEqual(step.request["timeoutMS"], 20)
            value = dict(step.expect.fields)
            check(with_cap.expect, value, {})
            self.assertFalse(wire.comparison(step.review, value))
            for change in ({"faults": 1}, {"beforeMore": False}, {"maxTimeMS": [False, True, False]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**value, **change}, {})

    def test_separate_result(self):
        plan = model.history(model.PROFILES[0], "ordinary")
        step, = plan.steps
        value = {"nonzero": False, "first": False, "beforeMore": False, "result": "serverError",
                 "code": 2, "commands": ["find"], "maxTimeMS": [False], "faults": 0}
        self.assertTrue(wire.comparison(step.review, value))
        with self.assertRaises(Violation):
            check(step.expect, value, {})
        rows = [{"history": plan.name, "sample": value}]
        separate = [{"history": plan.name, "matched": True}]
        target.summarize(rows, [plan], [], separate)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], [])
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [(plan.name, 1, step)], separate)
        value["maxTimeMS"] = []
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], separate)

    def test_validation(self):
        for action in model.VALIDATION:
            step, = model.history(model.PROFILES[0], action).steps
            check(step.expect, {"result": "invalid"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"result": "timeout"}, {})
            with self.assertRaises(ValueError):
                target.observe((1,), dict(step.request, cursor={}), Path("node"))


class NodeObserverTests(unittest.TestCase):
    def test_pinned_versions(self):
        release = {p["name"]: p["version"] for p in node_observer.identity()}
        self.assertEqual(release["mongodb"], "7.1.0")
        self.assertEqual(release["node"], "24.15.0")
        self.assertEqual(len(release), len(node_observer.PACKAGES))
        for port in (0, True, 65536, "1"):
            with self.assertRaises(ValueError):
                node_observer.execute(Path("node"), (port,), {})

    def test_regular_package_files_only(self):
        row = {"name": "example", "version": "2.0.0"}
        for name in ("package/package.json", "package/../escape", "package/file"):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                archive = root / "sample.tgz"
                with tarfile.open(archive, "w:gz") as output:
                    info = tarfile.TarInfo(name)
                    if name.endswith("/file"):
                        info.type = tarfile.SYMTYPE
                        info.linkname = "external"
                    else:
                        info.size = len(json.dumps(row).encode())
                    output.addfile(info, BytesIO(json.dumps(row).encode()))
                if name.endswith("json"):
                    node_observer.unpack(archive, root, row)
                    self.assertTrue((root / "node_modules/example/package.json").is_file())
                else:
                    with self.assertRaises(ValueError):
                        node_observer.unpack(archive, root, row)
