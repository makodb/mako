from dataclasses import replace
import unittest

import sources
from mongo80 import crud_aggregate, crud_pairs, crud_surface
from mongo80.terms import Bind, Long, Unsupported


class CrudPairs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.table = crud_surface.index(sources.rows("crud_bindings"))
        cls.plans = crud_pairs.programs(cls.table)
        cls.by_name = {p.name: p for p in cls.plans}

    def call(self, method, field, present=True, receiver="Collection"):
        prefix = f"driver-arg_{receiver}_{method}_{field}_"
        plan = self.by_name[prefix + ("set" if present else "omit")]
        step, = [s for s in plan.steps if any(k.startswith("client.crud_") for k in s.rules)]
        return step

    def test_each_read_option_has_two_independent_histories(self):
        data = crud_pairs.summary(self.table, self.plans)
        methods = {"Collection." + name for name in ("find", "findOne", "count", "countDocuments",
                                                     "estimatedDocumentCount", "distinct", "aggregate")}
        methods.add("Database.aggregate")
        self.assertEqual(sum(len(data[k]) for k in methods), 76)
        for key in methods:
            options = self.table[key]["options"]
            self.assertCountEqual(data[key], [f["name"] for f in options if f["state"] != crud_surface.NEWER])
        with self.assertRaises(Unsupported):
            crud_pairs.summary(self.table, self.plans[:-1])
        with self.assertRaises(Unsupported):
            crud_pairs.summary(self.table, [self.plans[1], *self.plans[1:]])
        pair = next(crud_pairs.selections())
        for bad in (replace(pair, field="filter"), replace(pair, field="rawData", value=True),
                    replace(pair, key="Collection.invalid")):
            with self.assertRaises(Unsupported):
                list(bad.histories(self.table))

    def test_find_one_and_find_use_the_same_function_with_distinct_options(self):
        for field in ("returnKey", "skip", "sort", "min", "max", "showRecordId", "projection"):
            first = self.call("findOne", field)
            full = self.call("find", field)
            self.assertEqual(first.request["api"], full.request["api"])
            self.assertTrue(first.request["opts"]["singleBatch"])
            self.assertEqual(first.request["opts"]["limit"], 1)
            self.assertNotIn("limit", full.request["opts"])
            self.assertEqual(len(first.expect.fields["rows"]), 1)
            self.assertIn(field, self.call("findOne", field, False).expect.fields["events"][0]["command"].absent)
        self.assertIsInstance(self.call("find", "showRecordId").expect.fields["rows"][0]["$recordId"], Bind)
        self.assertEqual([r["_id"] for r in self.call("find", "max").expect.fields["rows"]], [1, 2, 3])
        self.assertEqual([r["_id"] for r in self.call("find", "min").expect.fields["rows"]], [3, 4, 5])

    def test_released_and_removed_legacy_options_require_different_verdicts(self):
        for method in ("find", "findOne"):
            self.assertIs(self.call(method, "oplogReplay").expect.fields["success"], True)
            for key in ("snapshot", "maxScan"):
                fields = self.call(method, key).expect.fields
                self.assertFalse(fields["success"])
                self.assertEqual(fields["error"].fields["code"], 40415)
                self.assertEqual(fields["rows"], [])
                self.assertTrue(self.call(method, key, False).expect.fields["success"])

    def test_comment_continuations_and_ordinary_deadlines(self):
        for receiver, method in (("Collection", "find"), ("Collection", "aggregate"), ("Database", "aggregate")):
            for present in (True, False):
                step = self.call(method, "comment", present, receiver)
                events = step.expect.fields["events"]
                self.assertEqual([e["name"] for e in events], [method, "getMore", "getMore"])
                for e in events:
                    cmd = e["command"]
                    if present:
                        self.assertEqual(cmd.fields["comment"], step.request["opts"]["comment"])
                    else:
                        self.assertIn("comment", cmd.absent)
                if receiver == "Database":
                    self.assertEqual(events[1]["command"].fields["collection"], "$cmd.aggregate")
            deadline = self.call(method, "maxAwaitTimeMS", receiver=receiver)
            self.assertIn("maxAwaitTimeMS", deadline.request["opts"])
            for event in deadline.expect.fields["events"]:
                self.assertIn("maxAwaitTimeMS", event["command"].absent)
                self.assertIn("maxTimeMS", event["command"].absent)
            if method == "aggregate":
                self.assertEqual(deadline.review.rule, crud_aggregate.SUGGESTED)
                for e in deadline.review.expect.fields["events"][1:]:
                    self.assertEqual(e["command"].fields["maxTimeMS"], 37)
            else:
                self.assertFalse(hasattr(deadline, "review"))

    def test_window_options_move_to_stages_only_for_count_documents(self):
        for name in ("skip", "limit"):
            helper = self.call("countDocuments", name)
            fallback = self.call("count", name)
            cmd = helper.expect.fields["events"][0]["command"]
            self.assertIn(name, cmd.absent)
            self.assertEqual(cmd.fields["pipeline"][1], {"$" + name: helper.request["opts"][name]})
            self.assertEqual(helper.expect.fields["count"], 2)
            self.assertIs(type(helper.expect.fields["count"]), Long)
            self.assertIn(name, fallback.expect.fields["events"][0]["command"].fields)
            self.assertEqual(fallback.expect.fields["reply"].fields["n"].value, 2)
