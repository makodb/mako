from dataclasses import replace
import unittest

import contract
from mongo80 import redistribution as reshape
from mongo80.terms import Long, Timestamp, Violation, check, same_pattern


class ReshardingDecisions(unittest.TestCase):
    def test_wait_before_decision_only_in_coordinator_schedule(self):
        immediate, ready = reshape.schedules(), reshape.cloned()
        self.assertEqual(len(immediate), len(ready))
        self.assertEqual({h.name for h in ready},
                         {"place_refine_clone_" + name for name in ("commit", "abort", "redistribute")})
        for before, after in zip(immediate, ready):
            self.assertEqual(len(after.steps), len(before.steps) + 1)
            self.assertFalse(any("reshape.ready" in s.rules for s in before.steps))
            marker, = (s for s in after.steps if "reshape.ready" in s.rules)
            i = after.steps.index(marker)
            watch, insert = after.steps[i - 2:i]
            decision, original = after.steps[i + 1:i + 3]
            self.assertEqual((watch.command, insert.command, original.command), ("aggregate", "insert", "reshardCollection"))
            self.assertEqual(original.start_before, 4)
            self.assertEqual(decision.command, before.steps[i].command)
            self.assertEqual(before.steps[i + 1].start_before, 3)
            ns = decision.request[decision.command]
            self.assertEqual(original.request["reshardCollection"], ns)
            self.assertEqual(marker.request["filter"], {"ns": ns, "cloneTimestamp": {"$exists": True}})
            self.assertEqual(marker.request["$db"], "config")
            self.assertIn("reshape.observe", watch.rules)
            self.assertTrue(same_pattern(before.steps[i + 1].request["key"], original.request["key"]))
            self.assertEqual(original.request.get("forceRedistribution", False), after.name.endswith("redistribute"))
            check(decision.expect, {"ok": 1}, {})
            if decision.command == "abortReshardCollection":
                self.assertIn("reshape.abort_code", original.rules)
                check(original.expect, {"ok": 0, "code": 341, "errmsg": "aborted"}, {})
                for reply in ({"ok": 1}, {"ok": 0}, {"ok": 0, "code": 339, "errmsg": "missing"}):
                    with self.assertRaises(Violation):
                        check(original.expect, reply, {})
            else:
                check(original.expect, {"ok": 1}, {})
            data = after.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([d["_id"] for d in data], [1, 2, 3, 4, 5])

    def test_only_the_named_coordinator_allows_progress(self):
        for h in reshape.cloned():
            step, = (s for s in h.steps if "reshape.ready" in s.rules)
            ns = step.request["filter"]["ns"]
            row = {"ns": ns, "cloneTimestamp": Timestamp(1 << 32)}

            def cursor(*rows):
                return {"ok": 1, "cursor": {"id": Long(0), "ns": "config.reshardingOperations", "firstBatch": list(rows)}}

            check(step.pending, cursor(), {})
            check(step.expect, cursor(row), {})
            for bad in (cursor({**row, "ns": "db.other"}), cursor({**row, "cloneTimestamp": Timestamp(0)}),
                        cursor(row, row), cursor({"ns": ns})):
                for predicate in (step.pending, step.expect):
                    with self.assertRaises(Violation):
                        check(predicate, bad, {})
            for bad in (replace(step, pending=None), replace(step, request={**step.request, "filter": {}})):
                edited = replace(h, steps=tuple(bad if s is step else s for s in h.steps))
                with self.assertRaisesRegex(ValueError, "private resharding"):
                    contract.validate([edited], contract.rulebook())
