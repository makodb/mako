"""Provider input selection and isolated replay of the named source predictions."""

from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from mongo80 import oidc_files as model
from mongo80.terms import Unsupported
import oidc_files_target as target


class ProviderTests(unittest.TestCase):
    def test_documented_order_and_default(self):
        self.assertEqual(model.provider("k8s", ["azure", "aws"]), "azure")
        self.assertEqual(model.provider("k8s", ["aws", "azure"]), "azure")
        self.assertEqual(model.provider("k8s", ["aws", "test"]), "aws")
        self.assertEqual(model.provider("k8s", []), "serviceAccount")
        self.assertEqual(model.provider("test", ["test", "aws"]), "test")
        self.assertIsNone(model.provider("test", ["aws"]))
        with self.assertRaises(Unsupported):
            model.provider("k8s", ["other"])

    def test_only_fresh_private_paths_reach_the_child(self):
        for keys in model.CASES.values():
            env = dict.fromkeys(model.VARIABLES.values(), "unrelated")
            with TemporaryDirectory() as tmp:
                target.populate(Path(tmp), keys, env)
                self.assertEqual(set(env), {model.VARIABLES[k] for k in keys})
                for path in env.values():
                    self.assertEqual(Path(path).parent, Path(tmp))
                    self.assertEqual(Path(path).stat().st_mode & 0o777, 0o600)
            self.assertFalse(any(Path(path).exists() for path in env.values()))
        bad = deepcopy(model.history("both"))
        bad.steps[0].request["files"] = []
        with self.assertRaises(ValueError):
            target.observe(27018, bad, None)

    def test_replay_requires_the_independent_file_order(self):
        plan = model.history("both")
        sample = {"files": ["aws"], "wire": ["hello", "saslStart", "find"],
                  "success": True, "authError": False, "finds": ["find"], "activations": 0}
        published = [{"history": plan.name, "matched": True}]
        rows = [{"history": plan.name, "sample": sample}]
        target.summarize(rows, [plan], [], published)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [(plan.name, 1, None)], published)
        sample["files"] = ["azure"]
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [(plan.name, 1, None)], published)
        published[0]["matched"] = False
        target.summarize(rows, [plan], [(plan.name, 1, None)], published)

    def test_refresh_and_error_do_not_match_the_same_evidence(self):
        plan = model.history("refresh")
        sample = {"files": ["azure", "updated"], "wire": ["hello", "saslStart", "find", "saslStart", "find"],
                  "success": True, "authError": False, "finds": ["find", "find"], "activations": 1}
        def check(value):
            target.summarize([{"history": plan.name, "sample": value}], [plan], [(plan.name, 1, None)], [])
        check(sample)
        for change in ({"authError": True}, {"files": ["azure", "azure"]}, {"files": []},
                       {"activations": False}, {"activations": 0}, {"files": ["azure", "external"]}):
            with self.assertRaises(ValueError):
                check({**sample, **change})
