import unittest
from dataclasses import replace

import contract
from mongo80 import operator_clients
from mongo80.terms import Unsupported, Violation, check


class OperatorClientTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {h.name: h.steps for h in contract.compile_plans("driver-operators")}

    def test_both_forms_must_send_the_declared_stage_array(self):
        for name in operator_clients.PIPELINES:
            seed, *calls, read = self.plans["driver-operator_" + name]
            self.assertEqual(seed.request["api"], "mongoc_collection_insert_many")
            self.assertEqual(read.request["api"], "mongoc_collection_find_with_opts")
            self.assertGreater(len(calls), 0)
            self.assertEqual(len(calls) % 2, 0)
            for bare, wrapped in zip(calls[::2], calls[1::2]):
                stages = bare.request["pipeline"]
                self.assertIsInstance(stages, list)
                self.assertEqual(wrapped.request["pipeline"], {"pipeline": stages})
                for call in (bare, wrapped):
                    self.assertIn("client.operator_pipeline", call.rules)
                    self.assertEqual(call.request["api"], "mongoc_collection_aggregate")
                    event, = call.expect.fields["events"]
                    command = event["command"]
                    self.assertEqual(command.fields["pipeline"], stages)
                    self.assertEqual(command.fields["aggregate"], seed.request["collection"])
                    self.assertEqual(command.fields.get("let"), call.request["opts"].get("let"))
                    with self.assertRaises(Violation):
                        check(command, {**command.fields, "pipeline": stages[:-1]}, {})

    def test_boolean_cursor_preserves_value_type_and_cardinality(self):
        for call in self.plans["driver-operator_boolean"][1:3]:
            rows = call.expect.fields["rows"]
            self.assertIs(rows[0]["universal"], True)
            check(rows, rows, {})
            for bad in (False, 1):
                with self.assertRaises(Violation):
                    check(rows, [{**rows[0], "universal": bad}, *rows[1:]], {})
            with self.assertRaises(Violation):
                check(rows, rows[:-1], {})

    def test_driver_recomputes_from_inputs_and_rejects_unmodeled_changes(self):
        histories = list(contract.compile_plans("aggregate"))
        i = next(i for i, h in enumerate(histories) if h.name == "aggregate-boolean")
        h = histories[i]
        seed, stage, read = h.steps

        def with_step(revision):
            edited = replace(h, steps=(seed, revision, read))
            return list(operator_clients.pipelines([*histories[:i], edited, *histories[i + 1:]]))

        generated = with_step(replace(stage, expect=None))
        plan = next(p for p in generated if p.name == "driver-operator_boolean")
        self.assertIs(plan.steps[1].expect.fields["rows"][0]["universal"], True)
        for invalid in (replace(stage, request={**stage.request, "cursor": {"batchSize": 1}}),
                        replace(stage, flags=2), replace(stage, reopen_before=True)):
            with self.assertRaises(Unsupported):
                with_step(invalid)
        with self.assertRaises(Unsupported):
            list(operator_clients.pipelines(histories[:i] + histories[i + 1:]))

    def test_array_filter_location_and_positional_effects(self):
        calls = self.plans["driver-operator_edits"]
        filtered = [s for s in calls if "client.array_filters" in s.rules]
        self.assertEqual([s.request["api"] for s in filtered],
                         ["mongoc_collection_update_one", "mongoc_collection_update_many"])
        for step in filtered:
            event, = step.expect.fields["events"]
            command = event["command"]
            self.assertIn("arrayFilters", command.absent)
            op, = command.fields["updates"]
            filters = step.request["opts"]["arrayFilters"]
            self.assertEqual(op.fields["arrayFilters"], filters)
            self.assertEqual(filters, [{"n": {"$gte": 5}}])
        reads = [s.expect.fields["rows"] for s in calls if s.command == "find"]
        self.assertEqual([r[0]["a"] for r in reads[:4]], [[1, 8, 3], [2, 9, 4], [2, 8, 4], [2, 7, 4]])
        self.assertEqual([r[1]["a"] for r in reads[:4]], [[4], [5], [5], [4]])
        self.assertEqual(reads[-1], [{"_id": 1, "a": [2], "tags": ["a"]}, {"_id": 2, "a": [4]}])
        self.assertEqual(calls[-2].expect.fields["reply"].fields["modifiedCount"], 0)

    def test_set_on_insert_and_update_pipeline_results(self):
        calls = self.plans["driver-operator_modifiers"]
        insert, after_insert, modify, after_modify = calls[-4:]
        self.assertEqual(insert.expect.fields["reply"].fields["upsertedId"], 3)
        self.assertIn("upsertedId", modify.expect.fields["reply"].absent)
        for n, step in enumerate((after_insert, after_modify), 1):
            self.assertEqual(step.expect.fields["rows"], [
                {"_id": 1, "v": 8}, {"_id": 2, "v": -8}, {"_id": 3, "first": 11, "visits": n}])
        with self.assertRaises(Violation):
            check(modify.expect.fields["reply"], {"matchedCount": 0, "modifiedCount": 0,
                                                  "upsertedCount": 1, "upsertedId": 3}, {})

    def test_diagnostics_restrict_the_operation_and_cache_domains(self):
        seed, _, cache, current = self.plans["driver-operator_diagnostics"]
        args = current.request["command"]
        self.assertEqual(current.request["database"], "admin")
        self.assertEqual(args["aggregate"], 1)
        options, predicate = args["pipeline"]
        self.assertIs(options["$currentOp"]["allUsers"], False)
        self.assertEqual(predicate["$match"]["command.comment"], seed.request["command"]["comment"])
        self.assertEqual(predicate["$match"]["ns"],
                         seed.request["database"] + "." + seed.request["command"]["insert"])
        self.assertEqual(cache.request["command"]["readConcern"], {"level": "local"})
        for call in (cache, current):
            cursor = call.expect.fields["reply"].fields["cursor"]
            with self.assertRaises(Violation):
                check(cursor.fields["firstBatch"], [{"unexpected": 1}], {})
