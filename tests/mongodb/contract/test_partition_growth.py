from dataclasses import replace
import unittest

import contract
from mongo80 import partition_growth as growth
from mongo80.terms import Violation, check


class RoutedGrowthTests(unittest.TestCase):
    def test_move_then_acknowledge_growth_on_each_owner(self):
        for plan in growth.histories():
            steps = [s for s in plan.steps if "partition.growth" in s.rules]
            large = "bytes" in plan.name
            additions = [s for s in steps if s.command == "insert"]
            self.assertEqual(len(additions), 2)
            for step in additions:
                docs = step.request["documents"]
                self.assertEqual(len(docs), 5 if large else 281)
                if large:
                    self.assertGreater(sum(d["payload"].size for d in docs), 4 * 1024 * 1024)
                check(step.expect, {"ok": 1.0, "n": len(docs)}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1.0, "n": len(docs) - 1}, {})
            self.assertEqual(additions[0].request["documents"][0]["_id"] > 0, plan.name.endswith("_east"))
            initial = next(s.request["documents"] for s in plan.steps if s.command == "insert")
            rows = [*initial, *(d for s in additions for d in s.request["documents"])]
            merged = sorted(rows, key=lambda d: (-d["rank"], d["_id"]))
            selection = next(i for i, s in enumerate(steps) if "skip" in s.request)
            window = steps[selection].request
            expected = [{"_id": d["_id"]} for d in merged[window["skip"]:][:window["limit"]]]
            page = selection
            observed = []
            while page == selection or steps[page].command == "getMore":
                fields = steps[page].expect.fields["cursor"].fields
                observed.extend(fields["firstBatch" if page == selection else "nextBatch"])
                page += 1
            self.assertEqual(observed, expected)
            self.assertGreater(page - selection, 2)
            self.assertEqual(len({d["_id"] for d in observed}), len(expected))

    def test_client_requires_every_continuation_and_key(self):
        step = growth.client().steps[-1]
        events = step.expect.fields["events"]
        self.assertEqual([event["name"] for event in events], ["find"] + ["getMore"] * 9)
        rows = step.expect.fields["rows"]
        self.assertEqual(len(rows), 566)
        for wrong in (rows[:-1], [*rows[1:], rows[0]], [*rows[:300], *rows[299:]]):
            with self.assertRaises(Violation):
                check(rows, wrong, {})

    def test_endpoint_selection_cannot_change(self):
        plan = growth.history(False, True)
        steps = tuple(replace(s, on_member=True) if "partition.growth" in s.rules else s for s in plan.steps)
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, steps=steps)], contract.rulebook())
