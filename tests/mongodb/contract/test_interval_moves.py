from dataclasses import replace
import unittest

import contract
import run
from mongo80 import interval_moves as moves, owners, partitions
from mongo80.terms import Unsupported


class IntervalTests(unittest.TestCase):
    def interval(self):
        m = partitions.Intervals("config")
        m.split(0)
        m.split(100)
        return m

    def test_examples_resolve_endpoints_and_only_cut_when_needed(self):
        cases = [(0, 100), (10, 30), (0, 20), (40, 100),
                 (0, 100), (10, 100), (0, 100), (0, 10)]
        for args, expected in zip(moves.EXAMPLES, cases, strict=True):
            p = self.interval()
            self.assertEqual(moves.selection(p, *args), expected)
            lo, hi = expected
            self.assertEqual(p.cuts, sorted({0, lo, hi, 100}))
            self.assertEqual(p.shards.count("east"), 1)
            self.assertEqual([p.owner(x) for x in (lo-1, lo, hi-1, hi)], ["config", "east", "east", "config"])

    def test_reject_a_crossing_empty_or_infinite_interval_before_any_effect(self):
        for args in [(None, None), (None, 0), (100, None), (10, 0), (10, 10), (0, 101),
                     (False, 100), (-5, 10), (0, 40.0)]:
            p = self.interval()
            with self.assertRaises(Unsupported):
                moves.selection(p, *args)
            self.assertEqual(p.cuts, [0, 100])
            self.assertEqual(p.shards, ["config"] * 3)

    def test_recipient_reads_include_the_lower_but_never_the_upper_endpoint(self):
        for h, (low, high) in zip(moves.histories(), moves.EXAMPLES, strict=True):
            call, = [s for s in h.steps if s.command == "moveRange"]
            self.assertEqual("min" in call.request, low is not None)
            self.assertEqual("max" in call.request, high is not None)
            self.assertNotIn("_waitForDelete", call.request)
            lo = 0 if low is None else low
            hi = 100 if high is None else high
            seen = [s for s in h.steps if "interval.rows" in s.rules and s.command == "find"]
            before, all_rows, after, edited = seen
            self.assertTrue(all(type(s) is owners.DataStep for s in (before, after)))
            self.assertFalse(any(s.on_member for s in seen))
            def docs(step):
                return {d["_id"]: d["rank"] for d in step.expect.fields["cursor"].fields["firstBatch"]}
            original = docs(all_rows)
            self.assertEqual(docs(before), {k: v for k, v in original.items() if lo <= k < hi})
            self.assertEqual(docs(after)[lo], original[lo]+12)
            self.assertNotIn(hi, docs(after))
            self.assertEqual(docs(edited), {k: v + 12*(k in (lo, hi)) for k, v in original.items()})
            fake = replace(call, request={**call.request, "min": {"_id": 101}})
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([replace(h, steps=tuple(fake if s is call else s for s in h.steps))],
                                  contract.rulebook())

    def test_single_monitored_admin_command_and_continued_cursor(self):
        groups = list(run.deployments(run.selected("intervals", None)))
        self.assertEqual(len(groups), 9)
        h, = [p[-1] for _, p in groups if p[-1].name.startswith("driver-")]
        call, = [s for s in h.steps if s.command == "moveRange"]
        self.assertEqual(call.request["api"], "mongoc_client_command_simple")
        self.assertEqual(call.request["database"], "admin")
        self.assertEqual(call.request["command"]["min"], {"_id": 10})
        self.assertEqual(call.request["command"]["max"], {"_id": 30})
        self.assertEqual(len(call.expect.fields["events"]), 1)
        self.assertEqual([e["name"] for e in h.steps[-1].expect.fields["events"]], ["find", "getMore", "getMore"])
