from copy import deepcopy
import unittest

from mongo80 import timeout_prose as model
from mongo80.terms import Violation, check
import timeout_target


class TimeoutBatchTests(unittest.TestCase):
    def result(self, bulk):
        name = "bulkWrite" if bulk else "insert"
        data = {"install": {"ok": 1.0, "count": 1}, "off": {"ok": 1.0, "count": 3},
                "limits": [model.BSON, model.MESSAGE], "timeout": True, "models": 3 if bulk else 50,
                "decreasing": True, "events": [{"database": "admin" if bulk else "db", "command": name,
                    "namespace": "db.coll", "maxTimeMS": budget} for budget in (2000, 990)]}
        if bulk:
            data["bulkError"] = {"outerTimeoutFlag": False, "nestedTimeoutInMessage": True,
                                 "inserted": 2, "writeErrors": 0, "concernErrors": 0}
        return data

    def test_one_timeout_per_call(self):
        for bulk in (True, False):
            program = model.batches(bulk)
            step, = program.steps
            result = self.result(bulk)
            check(step.expect, result, {})
            self.assertGreater(step.request["count"] * step.request["size"], model.MESSAGE)
            for field, value in (("timeout", False), ("models", 1), ("events", result["events"][:1]),
                                 ("decreasing", False), ("off", {"ok": 1.0, "count": 2})):
                with self.assertRaises(Violation):
                    check(step.expect, {**result, field: value}, {})

    def test_partial_bulk_result_and_exposed_timeout(self):
        step, = model.batches(True).steps
        result = self.result(True)
        for key, value in (("nestedTimeoutInMessage", False), ("inserted", 1),
                           ("writeErrors", 1), ("concernErrors", 2)):
            bad = {**result, "bulkError": {**result["bulkError"], key: value}}
            with self.assertRaises(Violation):
                check(step.expect, bad, {})

    def test_batch_budget_and_report(self):
        p = model.batches(False)
        sites = [(p.name, 1, p.steps[0])]
        row = timeout_target.measurement(p, self.result(False))
        self.assertEqual(timeout_target.summarize([row], sites), [row])
        for first, second in ((1900, 2000), (900, 900), (2001, 900), (1900, 0), (1900, 992)):
            bad = deepcopy(row)
            for event, value in zip(bad["sample"]["events"], (first, second), strict=True):
                event["maxTimeMS"] = value
            with self.assertRaises(ValueError):
                timeout_target.summarize([bad], sites)

    def test_no_unregistered_documents_or_delays(self):
        req = model.batches(True).steps[0].request
        for key, value in (("size", 30000000), ("timeoutMS", 4000), ("count", 4)):
            with self.assertRaises(ValueError):
                timeout_target.batches(123, {**req, key: value})
