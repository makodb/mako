"""Clock fields on the retry and the next operation have independent predictions."""

from dataclasses import replace
import unittest

import driver_model
import driver_tail
import private_profiles
from mongo80 import retry_clocks as model
from mongo80.terms import Unsupported, Violation, same_pattern


class ClockTests(unittest.TestCase):
    def test_matrix_and_released_predictions(self):
        names = {c.name: c for c in model.CASES}
        self.assertEqual((len(names), len(model.PUBLIC)), (38, 24))
        for case in model.PUBLIC:
            plan, script = case.compile()
            guard = driver_tail.condition(plan, 1 if case.mode == "implicit" else 2)
            if not case.changes_retry:
                self.assertIsNone(guard)
                with self.assertRaises(Unsupported):
                    replace(case, release=True)
                continue
            other = names[case.name + "_261"]
            second, replies = other.compile()
            one = ("retry-clocks", case, plan, script)
            two = ("retry-clocks", other, second, replies)
            self.assertEqual(private_profiles.peer_relation(one, two), "same calls and replies")
            self.assertEqual(guard.name, second.name)
            self.assertTrue(same_pattern(plan.steps[-2].expect, second.steps[-2].expect))
            with self.assertRaises(ValueError):
                private_profiles.peer_relation(one, (*two[:3], ({"ok": 1}, *replies[1:])))

    def test_clock_source_and_read_concern(self):
        for case in model.CASES:
            plan, (error, success, *_) = case.compile()
            calls = [s for s in plan.steps if s.request["api"] == model.FIND]
            first, retry, last = [e["command"] for s in calls for e in s.expect.fields["events"]]
            self.assertEqual(first.fields["$clusterTime"], model.cluster(10))
            self.assertEqual(error["code"], 134)
            self.assertEqual(success["operationTime"], model.time(9))
            self.assertEqual("operationTime" in error, case.change in ("operation", "both"))
            self.assertEqual("$clusterTime" in error, case.change != "operation")
            for i, shape in enumerate((first, retry, last)):
                fresh = i == 2 or i == 1 and not case.release
                high = fresh and case.change in ("both", "cluster")
                self.assertEqual(shape.fields["$clusterTime"], model.cluster(12 if high else 10))
                concern = {"level": "majority"} if case.level else {}
                if fresh and case.mode == "causal":
                    if "operationTime" in error:
                        concern["afterClusterTime"] = model.time(11)
                    elif i == 2:
                        concern["afterClusterTime"] = model.time(9)
                self.assertEqual(shape.fields.get("readConcern"), concern or None)
                self.assertEqual("readConcern" in shape.absent, not concern)

    def test_wire_ids_and_events(self):
        data = [{"$clusterTime": model.cluster(x)} for x in (10, 12, 12)]
        observed = [{"events": [{"name": "find", "command": d} for d in data]}]
        reads = list(enumerate(data))
        driver_model.clock_events(observed, reads)
        for broken in (reads[:2], [*reads[:2], (1, reads[2][1])], [*reads[:2], (2, {})]):
            with self.assertRaises(Violation):
                driver_model.clock_events(observed, broken)

    def test_invalid_variants(self):
        for change in (dict(mode="all"), dict(change="all"), dict(level=1), dict(release=1)):
            with self.assertRaises(Unsupported):
                replace(model.Case("causal", "both", True), **change)
