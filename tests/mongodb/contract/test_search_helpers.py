"""Check search command shape and the distinct outcomes of an ignored error."""

import copy
import unittest

from mongo80 import search_helpers as model
from mongo80.terms import Unsupported, Violation, check
import search_helper_target as target


class SearchHelpers(unittest.TestCase):
    def test_selection_and_aggregation_arguments(self):
        for observer in ("node", "python"):
            for method in model.METHODS:
                step = model.history(observer, method).steps[0]
                body = step.expect.fields["events"][0]["command"]
                self.assertEqual(step.request["install"]["data"]["failCommands"], [next(iter(body))])
                if method in ("named", "list_missing", "all"):
                    expected = {} if method == "all" else {"name": model.NAME}
                    self.assertEqual(body["pipeline"], [{"$listSearchIndexes": expected}])
                    self.assertEqual(body["cursor"], {} if method == "all" else {"batchSize": 3})
                    if method != "all":
                        self.assertEqual(body["maxTimeMS"], 7300)
                        self.assertIs(body["allowDiskUse"], True)
                        self.assertEqual(body["comment"], "list-options")
                for key in ("readConcern", "writeConcern"):
                    self.assertNotIn(key, body)
                    sample = copy.deepcopy(step.expect.fields)
                    sample["events"][0]["command"][key] = {"level": "majority"}
                    with self.assertRaises(Violation):
                        check(step.expect, sample, {})

    def test_missing_list_and_missing_drop(self):
        step = model.history("python", "list_missing").steps[0]
        for outcome, code in (("server", 26), ("suppressed", None)):
            sample = {**step.expect.fields, "outcomes": [outcome], "code": [code]}
            target.validate(step, sample, False)
            check(step.expect, sample, {})
            with self.assertRaises(ValueError):
                target.validate(step, {**sample, "code": [None if code else 26]}, False)
        drop = model.history("node", "drop_missing").steps[0]
        with self.assertRaises(Violation):
            check(drop.review.expect, {**drop.expect.fields, "outcomes": ["server"] * 2, "code": [26, 26]}, {})

    def test_error_event_is_independent_of_user_result(self):
        plan = model.history("python", "drop_missing")
        step = plan.steps[0]
        good = step.expect.fields
        self.assertEqual(good["failures"], [26, 26])
        anomaly = {**good, "failures": [], "succeeded": [[0, 26], [0, 26]]}
        check(step.review.expect, anomaly, {})
        with self.assertRaises(Violation):
            check(step.expect, anomaly, {})
        row = {"history": plan.name, "sample": anomaly}
        secondary = [{"history": plan.name, "matched": True}]
        target.summarize([row], [plan], [], secondary)
        with self.assertRaises(ValueError):
            target.summarize([row], [plan], [(plan.name, 1, "")], secondary)
        with self.assertRaises(ValueError):
            target.summarize([row], [plan], [], [])
        for edit in ({"events": good["events"][:1]}, {"faults": 1}, {"configured": False},
                     {"succeeded": [[True, 26]]}, {"code": [0, None]}):
            with self.assertRaises(ValueError):
                target.summarize([{**row, "sample": {**anomaly, **edit}}], [plan], [], secondary)

    def test_only_registered_operations(self):
        for pair in (("unknown", "named"), ("node", "unknown")):
            with self.assertRaises(Unsupported):
                model.history(*pair)
