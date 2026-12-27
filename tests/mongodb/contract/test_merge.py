import unittest

import contract
import sources
from mongo80.output import example
from mongo80.terms import Long, Unsupported, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class MergeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p.steps for p in contract.compile_plans("merge")}

    def test_keep_replace_and_merge_derive_different_images(self):
        for actions, first, ids in (
                ("merge_insert", {"_id": 1, "x": 10, "old": 1, "copied": 10}, [1, 2, 3, 4]),
                ("replace_discard", {"_id": 1, "x": 10, "copied": 10}, [1, 4]),
                ("keepExisting_insert", {"_id": 1, "x": -1, "old": 1}, [1, 2, 3, 4])):
            steps = self.cases["output_merge_" + actions]
            after = rows(steps[-2])
            self.assertEqual(after[0], first)
            self.assertEqual([d["_id"] for d in after], ids)
            self.assertEqual(rows(steps[-1]), [{"_id": i, "x": i * 10} for i in (1, 2, 3)])

    def test_disputed_pair_preserves_state_and_original_acceptance_check(self):
        steps = self.cases["output_merge_keepExisting_discard"]
        operation = steps[-3]
        self.assertEqual(operation.review.rule, "merge.inert_accept")
        rejected = {"ok": 0, "code": 51181, "errmsg": "rejected"}
        check(operation.expect, rejected, {})
        with self.assertRaises(Violation):
            check(operation.expect, {**rejected, "code": 2}, {})
        with self.assertRaises(Violation):
            check(operation.review.expect, rejected, {})
        reply = {"ok": 1, "cursor": {"id": Long(0), "firstBatch": [], "ns": "db.source"}}
        check(operation.review.expect, reply, {})
        with self.assertRaises(Violation):
            check(operation.expect, reply, {})
        reply["cursor"]["id"] = Long(1)
        with self.assertRaises(Violation):
            check(operation.expect, reply, {})
        self.assertEqual(rows(steps[-2]), [{"_id": 1, "x": -1, "old": 1}, {"_id": 4, "x": 40}])

    def test_existing_and_incoming_variables_do_not_alias(self):
        for name in ("variables_0", "variables_1"):
            steps = self.cases["output_merge_" + name]
            self.assertEqual(rows(steps[-2]), [{"_id": 1, "x": -1, "received": 10, "before": -1},
                                               {"_id": 4, "x": 40}])

    def test_alternate_key_requires_unique_index_and_preserves_existing_id(self):
        for name in ("valid", "absent", "immutable"):
            steps = self.cases["output_merge_index_" + name]
            [write] = [s for s in steps if s.command == "aggregate"]
            self.assertEqual(write.expect.fields["ok"].value, int(name == "valid"))
            existing = {"_id": 9, "x": 10, "old": 1}
            if name == "valid":
                existing["incoming"] = 1
            self.assertEqual(rows(steps[-2]), [existing])

    def test_validation_accepts_valid_rows_on_both_sides_of_rejections(self):
        steps = self.cases["output_merge_mixed"]
        self.assertEqual(steps[-3].expect.fields["ok"].value, 0)
        self.assertEqual(rows(steps[-2]), [{"_id": i, "x": x} for i, x in ((1, 1), (2, 8), (3, 3), (5, 5))])

    def test_concern_is_inherited_and_rejection_cannot_change_output(self):
        for stage, ids in (("out", [3]), ("merge", [1, 2, 3])):
            steps = self.cases["output_levels_" + stage]
            self.assertIn("output.linearizable", steps[-2].rules)
            self.assertEqual(steps[-2].expect.fields["ok"].value, 0)
            self.assertEqual(rows(steps[-1]), [{"_id": i, "x": i} for i in ids])
            for level in ("majority", "local", "available", "linearizable"):
                [call] = [s for s in self.cases["driver-output-" + stage + "_" + level]
                          if s.command == "aggregate"]
                self.assertEqual(call.request["collectionReadConcern"], level)
                self.assertNotIn("readConcern", call.request["opts"])
                [event] = call.expect.fields["events"]
                self.assertEqual(event["command"].fields["readConcern"], {"level": level})
                self.assertIs(call.expect.fields["success"], level != "linearizable")
        selected = [r for r in sources.rows("examples") if r["suite"] in
                    ("aggregate-merge", "aggregate-out-readConcern")]
        self.assertEqual(len(selected), 9)
        self.assertTrue(all(r["status"] == "checked" for r in selected))
        self.assertTrue(any("isError" in r["assertions"] for r in selected))

    def test_out_of_scope_actions_do_not_publish(self):
        o = example("unknown_modes")
        for extra in ({"whenMatched": "unknown"}, {"whenNotMatched": "replace"}, {"on": ["x", "y"]},
                      {"let": {"a": "$x"}}):
            with self.assertRaises(Unsupported):
                o.run([{"$merge": {"into": o.destination.collection, **extra}}])
        self.assertEqual(len(o.steps), 1)
        self.assertFalse(o.destination.state.catalog.exists)
        o.run([{"$merge": {"into": o.destination.collection, "whenMatched": "keepExisting",
                           "whenNotMatched": "discard"}}])
        check(o.steps[-1].expect, {"ok": 0, "code": 51181, "errmsg": "unsupported combination"}, {})
        self.assertFalse(o.destination.state.catalog.exists)
