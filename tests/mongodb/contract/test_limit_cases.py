from collections import Counter
import unittest

from mongo80 import limit_cases as limits
from mongo80.client import ComparedCall
from mongo80.histories import seed
from mongo80.model import Model
from mongo80.terms import Bind, Kind, Long, Ref, Unsupported


class LimitedBatches(unittest.TestCase):
    def test_only_a_reached_positive_limit_disambiguates_an_exact_batch(self):
        m = Model("limited", "limited")
        m.issue({"insert": "limited", "documents": seed()})
        base = {"find": "limited", "sort": limits.ORDER, "batchSize": 5}
        for extra in ({}, {"limit": 0}, {"limit": 6}):
            with self.assertRaises(Unsupported):
                m.issue({**base, **extra})
        self.assertIsNone(m.issue({**base, "limit": 5, "singleBatch": True}))
        self.assertIsNone(m.issue({**base, "limit": 5}))
        last = m.finish().steps[-1]
        self.assertEqual(last.review.rule, "cursor.full_limit")
        held = last.review.expect.fields["cursor"].fields
        self.assertIs(held["id"], Kind.LIVE_CURSOR)
        self.assertEqual(last.expect.fields["cursor"].fields, {**held, "id": Long(0)})

    def test_both_cleanup_paths_consume_the_last_handle(self):
        plans = list(limits.histories())
        count = Counter()
        for p in plans:
            i, = [i for i, s in enumerate(p.steps) if "cursor.limit_exhaust" in s.rules]
            last = p.steps[i]
            count[last.command] += 1
            self.assertEqual(last.review.rule, "cursor.full_limit")
            self.assertIs(last.review.expect.fields["cursor"].fields["id"], Kind.LIVE_CURSOR)
            self.assertEqual(last.expect.fields["cursor"].fields["id"], Long(0))
            handle = p.steps[1].expect.fields["cursor"].fields["id"]
            self.assertIsInstance(handle, Bind)
            following = p.steps[2]
            if following.command == "getMore":
                self.assertEqual(following.request["getMore"], Ref(handle.name))
                self.assertIn("cursor.end", following.rules)
                self.assertEqual(len(following.expect.fields["cursor"].fields["nextBatch"]), 1)
            else:
                self.assertEqual(following.request["cursors"], [Ref(handle.name)])
                self.assertIn("cursor.closed", p.steps[3].rules)
                self.assertEqual(p.steps[3].request["getMore"], Ref(handle.name))
            for control in (s for s in p.steps[i+1:] if s.command == "find"):
                self.assertIn("cursor.end", control.rules)
                self.assertIs(type(control.expect.fields["cursor"].fields["id"]), Long)
        self.assertEqual(count, {"find": 6, "getMore": 6})

    def test_equal_option_predictions_differ_even_for_an_empty_result(self):
        for n in (1, 2, 4):
            for empty in (False, True):
                step = limits.calls(n, n, short=empty).steps[-1]
                self.assertIsInstance(step, ComparedCall)
                self.assertEqual(step.request["opts"]["batchSize"], n)
                actual = step.expect.fields
                other = step.review.expect.fields
                self.assertEqual(other["rows"], actual["rows"])
                self.assertEqual(len(other["rows"]), 0 if empty else n)
                self.assertEqual(len(other["events"]), 1)
                self.assertEqual(other["events"][0]["command"].fields["batchSize"], n+1)
                self.assertEqual(actual["events"][0]["command"].fields["batchSize"], n)
                self.assertEqual(len(actual["events"]), 1)
                self.assertEqual(actual["batches"][0].fields["id"], Long(0))
                self.assertEqual(actual["batches"][0].fields["count"], 0 if empty else n)

    def test_final_getmore_is_sized_for_the_remaining_documents_then_one(self):
        for n, size, expected in ((4, 3, [1]), (4, 2, [2]), (3, 1, [1, 1]), (2, 3, [])):
            step = limits.calls(n, size).steps[-1]
            if n > size:
                self.assertEqual(step.review.rule, limits.LIVE)
                last = step.review.expect.fields["events"][-1]["command"]
                self.assertIs(type(last.fields["batchSize"]), Long)
                self.assertEqual(last.fields["batchSize"], 1)
                self.assertEqual(step.review.expect.fields["batches"][-1].fields["count"], 0)
            else:
                self.assertFalse(hasattr(step, "review"))
            fields = step.expect.fields
            self.assertEqual([r["_id"] for r in fields["rows"]], list(range(1, n + 1)))
            actual = [e["command"].fields["batchSize"] for e in fields["events"][1:]]
            self.assertEqual(actual, expected)
            self.assertTrue(all(type(x) is Long for x in actual))
        first = limits.calls(1, 1, first=True).steps[-1]
        initial, = first.expect.fields["events"]
        self.assertIs(initial["command"].fields["singleBatch"], True)
        self.assertIn("batchSize", initial["command"].absent)
        with self.assertRaises(Unsupported):
            limits.calls(4, 3, first=True)
