import unittest

from mongo80 import timeout_gridfs as model
from mongo80.terms import Violation, check
import sources
import timeout_gridfs_target as target


class GridFSDeadlineTests(unittest.TestCase):
    def test_source_examples(self):
        rows = sources.rows("timeout_gridfs")
        self.assertEqual(len(rows), 4)
        for plan in model.histories()[:9]:
            req = plan.steps[0].request
            pos = {"close": 0, "abort": 1, "read": 3}[req["action"]]
            self.assertEqual(req["install"], rows[pos]["install"])
            self.assertEqual(req["timeoutMS"], 150)
            if pos == 3:
                self.assertEqual(req["file"], rows[2]["file"])
            elif pos == 1:
                self.assertEqual(req["bytes"], [1, 2, 3, 4])
                self.assertEqual(req["chunkSizeBytes"], 2)
            else:
                self.assertEqual(req["bytes"], [18])

    def test_download_requires_two_namespaces(self):
        plan = model.history(model.PROFILES[0], "read")
        step, = plan.steps
        sample = dict(step.expect, elapsedUS=151000)
        check(step.expect, sample, {})
        for change in ({"faults": 0}, {"opened": False}, {"timeout": False},
                       {"finds": ["db.fs.files"]}, {"finds": list(reversed(sample["finds"]))}):
            with self.assertRaises(Violation):
                check(step.expect, {**sample, **change}, {})

    def test_summary_checks_samples(self):
        plans = model.histories()[:9]
        self.assertEqual(len({p.name for p in plans}), 9)
        rows = [{"history": p.name, "sample": dict(p.steps[0].expect, elapsedUS=151000)} for p in plans]
        passed = [(p.name, 1, p.steps[0]) for p in plans]
        target.summarize(rows, plans, passed)
        with self.assertRaises(ValueError):
            target.summarize(rows, plans, passed[1:])
        with self.assertRaises(ValueError):
            target.summarize(rows[:-1], plans, passed)
        with self.assertRaises(ValueError):
            target.observe((27017,), dict(plans[0].steps[0].request, bytes=[0]))
        rows[-1]["sample"]["elapsedUS"] = False
        with self.assertRaises(ValueError):
            target.summarize(rows, plans, passed)


    def test_expiration_after_idle(self):
        for action in model.ACTIONS:
            plan = model.expiration(action)
            step, = plan.steps
            req = step.request
            self.assertNotIn("install", req)
            self.assertGreater(req["idleMS"], req["timeoutMS"])
            sample = dict(step.expect, idleUS=226000, elapsedUS=13)
            passed = [(plan.name, 1, step)]
            rows = [{"history": plan.name, "sample": sample}]
            target.summarize(rows, [plan], passed)
            for change in ({"expired": False}, {"result": "success"}, {"commands": [step.command]},
                           {"control": False}):
                with self.assertRaises(Violation):
                    check(step.expect, {**sample, **change}, {})
            sample["idleUS"] = 149999
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], passed)
