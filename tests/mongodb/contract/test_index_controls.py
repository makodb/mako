import unittest

from mongo80 import index_controls as idx, stable_client
from mongo80.client import ComparedCall
from mongo80.terms import Long, Violation, check


class IndexControls(unittest.TestCase):
    def test_single_name_and_star_are_paired_at_both_c_entry_points(self):
        seen = set()
        for plan in stable_client.ordinary(idx.histories()):
            _, create, before, drop, after, read = plan.steps
            star = drop.request["index"] == "*"
            seen.add((drop.request["api"], drop.request["index"]))
            self.assertEqual(isinstance(drop, ComparedCall), star)
            if star:
                self.assertEqual(drop.review.rule, idx.REFUSE)
                check(drop.review.expect, {"success": False, "error": {"message": "star"}, "events": []}, {})
                with self.assertRaises(Violation):
                    check(drop.review.expect, {"success": True, "events": []}, {})
            for step in (create, before, drop, after):
                command = step.expect.fields["events"][0]["command"]
                self.assertIn("rawData", command.absent)
            specs = create.expect.fields["events"][0]["command"].fields
            if drop.request.get("opts"):
                self.assertEqual(specs["writeConcern"], {"w": 1})
            self.assertTrue(all("writeConcern" not in row for row in specs["indexes"]))

            def names(step):
                return {row.fields["name"] for row in step.expect.fields["rows"].members}

            self.assertEqual(names(before), {"_id_", "x_1", "y_1"})
            self.assertEqual(names(after), {"_id_"} if star else {"_id_", "y_1"})
            self.assertEqual(read.expect.fields["rows"], [{"_id": 1, "x": 6, "y": 9}])
        self.assertEqual(seen, {("mongoc_collection_drop_index" + suffix, key)
                                for suffix in ("", "_with_opts") for key in ("*", "x_1")})

    def test_each_continuation_repeats_only_applicable_options(self):
        self.assertEqual(len({case.name for case in idx.CASES}), 4)
        for case in idx.CASES:
            plan, replies = case.compile()
            call, = plan.steps
            events = call.expect.fields["events"]
            self.assertEqual([e["name"] for e in events], ["listIndexes", "getMore", "getMore"])
            self.assertEqual([r["cursor"]["id"] for r in replies], [Long(917), Long(917), Long(0)])
            for i, e in enumerate(events):
                cmd = e["command"]
                self.assertEqual("comment" in cmd.fields, case.comment)
                self.assertEqual("batchSize" in cmd.fields, bool(i and case.batch))
                check(cmd, cmd.fields, {})
                with self.assertRaises(Violation):
                    check(cmd, {**cmd.fields, "comment": "replaced"}, {})
                with self.assertRaises(Violation):
                    check(cmd, {**cmd.fields, "batchSize": Long(2)}, {})
            self.assertEqual(call.expect.fields["rows"], [
                doc for r in replies for key in ("firstBatch", "nextBatch") for doc in r["cursor"].get(key, [])])
