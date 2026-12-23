import unittest

import contract
from mongo80 import query
from mongo80.terms import Long, Unsupported, Violation, check
from mongo80.view_cases import seeded, visible
from mongo80.views import write_error


def batch(step, field="firstBatch"):
    return step.expect.fields["cursor"].fields[field]


class ViewTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name: p.steps for p in contract.compile_plans("views")}

    def test_pipeline_and_caller_read_compose_after_current_source_writes(self):
        for name in ("live", "restart"):
            steps = self.plans["views_" + name]
            reads = [s for s in steps if s.command == "find" and "view.read" in s.rules]
            self.assertEqual(sum(s.reopen_before for s in reads), int(name == "restart"))
            for s in reads[:2]:
                self.assertEqual(batch(s), [{"_id": 2, "k": 0, "score": 20}])
                self.assertEqual(s.expect.fields["cursor"].fields["id"], Long(0))
            [more] = [s for s in steps if s.command == "getMore"]
            self.assertEqual([r["score"] for r in batch(reads[2]) + batch(more, "nextBatch")], [20, 30, 40, 50])
            self.assertEqual(batch(reads[3]), [{"score": 40}])
            self.assertEqual([r["score"] for r in batch(reads[4])], [35, 20, 40, 50, 60])
            self.assertEqual([r["score"] for r in batch(reads[5])], [40, 50, 60])
            self.assertEqual(batch(reads[6]), [{"_id": 6, "k": 1, "score": 60}])
            [group] = [s for s in steps if s.command == "aggregate"]
            self.assertEqual(batch(group), [{"_id": 0, "total": 60}, {"_id": 1, "total": 80}])

    def test_chain_tracks_replacement_and_unsupported_cycle_is_not_installed(self):
        view = seeded("test_chain")
        pipeline = visible(30)
        view.define("a", "base", pipeline)
        pipeline.clear()
        view.define("b", "a", [])
        with self.assertRaises(Unsupported):
            view.define("a", "b", [], modify=True)
        with self.assertRaises(Unsupported):
            view.drop("a")
        self.assertEqual([row["score"] for row in view.rows("b")], [30, 40, 50])
        steps = [s for s in self.plans["views_chain"] if s.command == "find"]
        self.assertEqual([[d["_id"] for d in batch(s)] for s in steps], [[3, 5], [6], [6, 7]])

    def test_write_error_requires_an_actual_failure_without_any_effects(self):
        error = {"index": 0, "code": 1, "errmsg": "write prevented"}
        for command in ("delete", "insert", "update", "findAndModify"):
            expected = write_error(command)
            check(expected, {"ok": 0, "errmsg": "rejected"}, {})
            reply = {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [error]}
            if command != "findAndModify":
                check(expected, reply, {})
            for invalid in ({"ok": 1}, {**reply, "n": 1}, {**reply, "writeErrors": []},
                            {**reply, "writeErrors": [{**error, "index": 1}]}):
                with self.assertRaises(Violation):
                    check(expected, invalid, {})

    def test_rejected_definitions_never_replace_a_live_definition(self):
        steps = self.plans["views_forbidden"]
        self.assertEqual(sum("view.no_output" in s.rules for s in steps), 12)
        for step in steps:
            if "view.describe" not in step.rules:
                continue
            if step.request["filter"]["name"] == "current":
                [row] = batch(step)
                self.assertEqual(row.fields["options"].fields["pipeline"], visible(40))
            else:
                self.assertEqual(batch(step), [])
        self.assertEqual([r["score"] for r in batch(steps[-1])], [40, 50])

    def test_view_collation_does_not_implicitly_follow_the_source(self):
        steps = self.plans["views_collation"]
        self.assertEqual([s.expect.fields["n"].value for s in steps if s.command == "count"], [1, 3, 3])
        self.assertEqual(sum("view.incompatible" in s.rules for s in steps), 1)
        self.assertEqual(sum("view.override" in s.rules for s in steps), 3)

    def test_position_and_multivalue_distinct_are_derived(self):
        steps = [s for s in self.plans["views_arrays"] if s.command == "distinct"]
        for step in steps:
            values = [4, 8, 12] if step.request["key"] == "readings.1.value" else [1, 2, 3, 4, 8, 12]
            check(step.expect, {"ok": 1, "values": values[::-1]}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "values": [*values, 4]}, {})
        rules = set()
        self.assertEqual(query.distinct([{"x": [9, 10]}], "y", None, rules), [])
        self.assertIn("read.distinct_missing", rules)
        for key in ("x.01", "x.2", "$x", "y.child"):
            with self.assertRaises(Unsupported):
                query.distinct([{"x": [9, 10]}], key, None, set())

    def test_open_questions_are_reproduced_without_skipping_required_checks(self):
        [single] = [s for s in self.plans["views_unbounded"] if s.review]
        rejected = {"ok": 0, "errmsg": "rejected"}
        check(single.expect, rejected, {})
        with self.assertRaises(Violation):
            check(single.review.expect, rejected, {})
        cursor = {"id": Long(0), "ns": single.request["$db"] + ".scores",
                  "firstBatch": [{"_id": 2, "k": 0, "score": 20}]}
        check(single.review.expect, {"ok": 1, "cursor": cursor}, {})
        cursor["id"] = Long(19)
        for ok in (0, 1):
            with self.assertRaises(Violation):
                check(single.expect, {"ok": ok, "cursor": cursor}, {})
        [natural] = [s for s in self.plans["views_natural"] if s.review]
        rows = batch(self.plans["views_natural"][-1])
        reply = {"ok": 1, "cursor": {"id": Long(0), "ns": natural.request["$db"] + ".mirror",
                                    "firstBatch": rows[::-1]}}
        check(natural.expect, reply, {})
        hint, = [s for s in self.plans["views_natural"] if "hint" in s.request]
        self.assertEqual(hint.request["hint"], {"$natural": 1})
        check(hint.expect, reply, {})
        for step in (hint, natural):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(natural.review.expect, reply, {})
        reply["cursor"]["firstBatch"].pop()
        with self.assertRaises(Violation):
            check(natural.expect, reply, {})

    def test_driver_created_handle_and_later_results(self):
        _, bad, good, first, count, grouped, write, last = self.plans["driver-views"]
        self.assertFalse(bad.expect.fields["success"])
        self.assertIn("name", bad.expect.absent)
        self.assertEqual(good.expect.fields["name"], first.request["collection"])
        self.assertEqual(count.expect.fields["count"], Long(2))
        self.assertEqual(grouped.expect.fields["rows"], [{"_id": 1, "total": 90}])
        self.assertEqual(last.expect.fields["rows"][0], {"_id": 1, "score": 50})
        self.assertNotEqual(write.request["collection"], last.request["collection"])
