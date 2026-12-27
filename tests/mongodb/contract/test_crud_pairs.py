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
        prefix = f"driver-arg_{receiver}_{method}_{field}_".replace(".", "_")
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
            self.assertCountEqual(data[key], [f["name"] for f in options
                                              if f["state"] not in (crud_surface.NEWER, crud_surface.EXCLUDED)])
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

    def test_all_eligible_positions_and_the_invalid_sort_have_controls(self):
        data = crud_pairs.summary(self.table, self.plans)
        self.assertEqual(len(self.plans), 368)
        self.assertEqual(sum(len(p.steps) for p in self.plans), 1576)
        self.assertEqual(sum(bool(cols) for cols in data.values()), 30)
        self.assertEqual({key for key, cols in data.items() if not cols},
                         {"Collection.WriteModel.insertOne", "MongoClient.WriteModel.insertOne"})
        for key in self.table:
            self.assertCountEqual(data[key], [f["name"] for f in self.table[key]["options"]
                                              if f["state"] not in (crud_surface.NEWER, crud_surface.EXCLUDED)])
        self.assertEqual(sum(len(cols) for cols in data.values()), 184)

    def test_later_fields_are_absent_on_primary_and_competing_commands(self):
        from mongo80.terms import Violation, check
        def status(key):
            return next(f["state"] for f in self.table["Collection." + key]["options"] if f["name"] == "querySettings")
        self.assertEqual(status("count"), crud_surface.EXCLUDED)
        self.assertEqual(status("countDocuments"), crud_surface.NEWER)
        for plan in self.plans:
            call, = [s for s in plan.steps if crud_pairs.VERSION in s.rules]
            for result in [call.expect] + ([call.review.expect] if hasattr(call, "review") else []):
                cmd = result.fields["events"][0]["command"]
                self.assertIn("rawData", cmd.absent)
                if call.command in ("find", "aggregate", "distinct") or plan.name.startswith("driver-arg_Collection_count_"):
                    self.assertIn("querySettings", cmd.absent)
        cmd = self.call("count", "skip").expect.fields["events"][0]["command"]
        check(cmd, dict(cmd.fields), {})
        for key in ("querySettings", "rawData"):
            with self.assertRaises(Violation):
                check(cmd, {**cmd.fields, key: False}, {})

    def test_two_types_of_bulk_keep_documents_and_results_separate(self):
        for receiver in ("Collection", "MongoClient"):
            call = self.call("bulkWrite", "ordered", receiver=receiver)
            event, = call.expect.fields["events"]
            self.assertIs(event["command"].fields["ordered"], False)
            default = self.call("bulkWrite", "ordered", False, receiver)
            self.assertTrue(default.expect.fields["events"][0]["command"].fields["ordered"])
            if receiver == "Collection":
                self.assertEqual(event["name"], "insert")
                self.assertEqual(call.expect.fields["reply"].fields["nInserted"], 1)
                self.assertEqual(default.expect.fields["reply"].fields["nInserted"], 0)
            else:
                self.assertEqual(event["name"], "bulkWrite")
                self.assertEqual(call.expect.fields["result"]["insertedCount"], 1)
                self.assertIn("result", default.expect.absent)
        verbose = self.call("bulkWrite", "verboseResults", receiver="MongoClient")
        self.assertFalse(verbose.expect.fields["events"][0]["command"].fields["errorsOnly"])
        for i, op in enumerate(("insert", "update", "delete")):
            self.assertEqual(list(verbose.expect.fields["result"][op + "Results"]), [str(i)])

    def test_missing_or_matched_filters_use_the_model_owning_the_command(self):
        from mongo80 import crud_bulk
        for method in ("updateOne", "updateMany"):
            key = "WriteModel." + method
            collection = self.call(key, "arrayFilters", False)
            client = self.call(key, "arrayFilters", False, "MongoClient")
            self.assertEqual(collection.request["api"], "mongoc_bulk_operation_execute")
            self.assertEqual(collection.expect.fields["code"], 2)
            self.assertEqual(client.request["api"], "mongoc_bulkwrite_execute")
            self.assertEqual(client.expect.fields["exception"]["writeErrors"]["0"]["code"], 2)
            self.assertEqual(self.call(key, "arrayFilters").expect.fields["reply"].fields["writeErrors"], [])
            self.assertTrue(self.call(key, "arrayFilters", receiver="MongoClient").expect.fields["success"])
        plans = list(crud_bulk.wire())
        self.assertEqual(len(plans), 8)
        self.assertEqual(sum("update.unbound_filter" in s.rules for p in plans for s in p.steps), 2)
        self.assertEqual(sum("bulk.unbound_filter" in s.rules for p in plans for s in p.steps), 2)

    def test_collection_writes_read_back_state_even_after_failure(self):
        from mongo80 import crud_writes
        data = crud_pairs.summary(self.table, self.plans)
        for method in crud_writes.SAMPLES:
            key = "Collection." + method
            self.assertCountEqual(data[key], [f["name"] for f in self.table[key]["options"]
                                              if f["state"] not in (crud_surface.NEWER, crud_surface.EXCLUDED)])
        for field in ("comment", "bypassDocumentValidation", "let", "hint", "collation", "sort", "upsert"):
            step = self.call("updateOne", field)
            cmd = step.expect.fields["events"][0]["command"]
            nested = cmd.fields["updates"][0]
            outer = field in ("comment", "bypassDocumentValidation", "let")
            present, absent = (cmd, nested) if outer else (nested, cmd)
            self.assertIn(field, absent.absent)
            self.assertEqual(present.fields[field], step.request["opts"][field])
            control = self.call("updateOne", field, False).expect.fields["events"][0]["command"]
            self.assertIn(field, control.absent if outer else control.fields["updates"][0].absent)
        for tag, expected in (("omit", [1, 2]), ("set", [1, 2, 3, 4])):
            plan = self.by_name["driver-arg_Collection_insertMany_ordered_" + tag]
            self.assertIs(plan.steps[1].expect.fields["success"], False)
            self.assertEqual([row["_id"] for row in plan.steps[2].expect.fields["rows"]], expected)

    def test_invalid_multi_sort_is_a_command_error_and_no_default(self):
        from mongo80 import crud_writes
        program = self.call("updateMany", "sort")
        reply = program.expect.fields["reply"]
        self.assertIn("writeErrors", reply.absent)
        self.assertEqual(reply.fields["errorReplies"][0].fields["code"].value, 9)
        self.assertNotIn("writeErrors", reply.fields)
        self.assertIn("writeErrors", program.review.expect.fields["reply"].fields)
        self.assertTrue(self.call("updateMany", "sort", False).expect.fields["success"])
        plans = list(crud_writes.wire_sort())
        self.assertEqual(len(plans), 4)
        self.assertEqual([s.steps[1].expect.fields["ok"].value for s in plans], [1, 1, 1, 0])
        self.assertEqual(plans[-1].steps[2].expect.fields["cursor"].fields["firstBatch"], crud_writes.ROWS)

    def test_one_missing_binding_has_distinct_error_envelopes(self):
        for method in ("updateOne", "updateMany", "findOneAndUpdate"):
            step = self.call(method, "arrayFilters", False)
            self.assertEqual(step.expect.fields["error"].fields["code"], 2)
            reply = step.expect.fields["reply"].fields
            if method == "findOneAndUpdate":
                self.assertEqual(reply["ok"].value, 0)
            else:
                self.assertEqual(reply["writeErrors"][0].fields["index"].value, 0)
                self.assertEqual(reply["matchedCount"], 0)
            self.assertTrue(self.call(method, "arrayFilters").expect.fields["success"])
        for method in ("findOneAndReplace", "findOneAndUpdate"):
            step = self.call(method, "returnDocument")
            self.assertIs(step.request["new"], True)
            self.assertNotEqual(step.expect.fields["reply"].fields["value"],
                                self.call(method, "returnDocument", False).expect.fields["reply"].fields["value"])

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
