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
