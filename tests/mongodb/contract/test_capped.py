import unittest

import contract
from mongo80.capped import Collection, ROOM, recovery
from mongo80.statistics import sample
from mongo80.terms import Long, Unsupported, Violation, check


class CappedTests(unittest.TestCase):
    def test_capped_scan_checks_the_restriction_and_the_published_exemption(self):
        plans = contract.compile_plans("capped")
        [scan] = [p for p in plans if p.name == "capped_scan"]
        registry = contract.rulebook()
        self.assertFalse(contract.mandatory_reviews([scan], registry))
        self.assertFalse(contract.mandatory_reviews([recovery()], registry))
        step, tail = scan.steps[6:8]
        self.assertEqual(step.review.rule, "capped.exempt")
        self.assertEqual(step.review.expect, scan.steps[-1].expect)
        failure = {"ok": 0, "code": 291, "codeName": "NoQueryExecutionPlans", "errmsg": "blocked"}
        check(step.expect, failure, {})
        with self.assertRaises(Violation):
            check(step.review.expect, failure, {})
        with self.assertRaises(Violation):
            check(step.expect, {**failure, "code": 2}, {})
        self.assertTrue(tail.request["tailable"])
        with self.assertRaises(Violation):
            check(tail.expect, {"ok": 1}, {})

    def test_oldest_is_independent_of_identifier_order(self):
        c = Collection("order")
        c.create(maximum=2)
        for key in (3, 1, 2, 3):
            c.insert(key)
        c.natural(-1)
        self.assertEqual(list(c.data), [2, 3])
        expect = c.m.steps[-1].expect.fields["cursor"]
        reply = {"id": Long(0), "ns": c.m.database + ".events", "firstBatch": [sample(3, 64), sample(2, 64)]}
        check(expect, reply, {})
        with self.assertRaises(Violation):
            check(expect, {**reply, "firstBatch": list(c.data.values())}, {})
        c.resize(maximum=0)
        c.insert(4)
        self.assertEqual(len(c.data), 3)
        with self.assertRaises(Unsupported):
            c.insert(4)

    def test_shrink_waits_for_an_insert_and_byte_limit_wins(self):
        c = Collection("bytes")
        c.create(maximum=8)
        for key in (9, 5, 2):
            c.insert(key, 2304)
        c.resize(size=0)
        self.assertEqual(c.size, ROOM)
        c.resize(size=4096)
        self.assertEqual(list(c.data), [9, 5, 2])
        c.insert(6, 2304)
        self.assertEqual(list(c.data), [6])
        c.stats()
        stats = c.m.steps[-1].expect.fields
        self.assertEqual((stats["size"].value, stats["count"].value), (2304, 1))
        with self.assertRaises(Violation):
            check(stats["maxSize"], ROOM, {})
        with self.assertRaises(Unsupported):
            c.insert(7, 4097)

    def test_clone_keeps_original_contents_and_conversion_loses_secondary_index(self):
        c = Collection("move")
        c.insert(1)
        c.m.issue({"createIndexes": c.name, "indexes": [{"name": "by_v", "key": {"v": 1}}]})
        self.assertIsNone(c.copy(c.name))
        self.assertIsNone(c.size)
        other = c.copy("archive")
        other.insert(2)
        c.insert(3)
        self.assertEqual(list(c.data), [1, 3])
        self.assertEqual(list(other.data), [1, 2])
        self.assertIn("by_v", c.m.state.catalog.indexes)
        c.copy()
        self.assertEqual(list(c.m.state.catalog.indexes), ["_id_"])
        with self.assertRaises(Unsupported):
            c.copy("second")

    def test_restart_checks_both_retention_and_future_eviction(self):
        history = recovery()
        self.assertIn(history, contract.compile_plans("storage"))
        [i] = [i for i, step in enumerate(history.steps) if step.reopen_before]
        self.assertEqual(history.steps[i-1].command, "fsync")
        reads = [s.expect.fields["cursor"].fields["firstBatch"]
                 for s in history.steps[i:] if "capped.natural" in s.rules]
        self.assertEqual([[r["_id"] for r in rows] for rows in reads], [[5, 18], [18, 3]])
