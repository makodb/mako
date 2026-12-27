from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import update_programs, writes
from mongo80.terms import Unsupported, Violation, check


class UpdatePrograms(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("update_programs")
        cls.plans = contract.compile_plans("published-updates")

    def test_no_published_answers_copied(self):
        self.assertEqual(len(self.plans), 14)
        index = {(r["suite"], r["testIndex"]): r["history"] for r in sources.rows("unified") if "history" in r}
        for item, plan in zip(self.inputs, self.plans, strict=True):
            self.assertEqual(index["crud/unified/" + item["suite"] + ".json", item["testIndex"]], plan.name)
            with self.assertRaises(Unsupported):
                update_programs.published({**item, "expectResult": {}})

    def test_root_promotion_only_restores_identity_on_existing_row_at_end(self):
        steps = [{"$replaceRoot": {"newRoot": "$t"}}, {"$set": {"copy": "$_id", "x": 2}}]
        apply = writes.pipeline(steps, set(), {})
        row = {"_id": 1, "t": {"a": 3}}
        self.assertEqual(apply(row), {"_id": 1, "a": 3, "x": 2})
        with self.assertRaises(Unsupported):
            apply({"_id": 1, "t": {"_id": 2}})
        with self.assertRaises(Unsupported):
            apply(row, inserting=True)

    def test_all_successes_have_array_events_and_final_reads(self):
        for i, plan in enumerate(self.plans[:5]):
            call, = (s for s in plan.steps if "client.pipeline_program" in s.rules)
            started, = call.expect.fields["events"]
            cmd = started["command"].fields
            if call.command == "findAndModify":
                pipeline = cmd["update"]
            else:
                op, = cmd["updates"]
                pipeline = (op.fields if hasattr(op, "fields") else op)["u"]
            self.assertEqual(len(pipeline), 2)
            rows = plan.steps[-1].expect.fields["rows"]
            self.assertEqual(len(rows), 2)
            if i in (0, 3):
                self.assertEqual(rows[0], {"_id": 1, "u": {"v": 1}, "foo": 1})
                self.assertEqual(rows[1], self.inputs[i]["documents"][1])

    def test_rejections_do_not_emit_commands_or_change_state(self):
        for item, plan in zip(self.inputs[5:], self.plans[5:], strict=True):
            seed, *calls, read = plan.steps
            self.assertEqual(seed.command, "insert")
            self.assertEqual(read.command, "find")
            self.assertEqual(read.expect.fields["rows"], item["documents"])
            rejected, = (s for s in calls if "client.reject_program" in s.rules)
            for step in calls:
                self.assertEqual(step.expect.fields["events"], [])
                self.assertNotIn("execute", step.request["api"])
            with self.assertRaises(Violation):
                check(rejected.expect.fields["events"], [{"name": "update"}], {})
            if len(calls) > 1:
                corrupted = replace(plan, steps=tuple(s for s in plan.steps if s != rejected))
                with self.assertRaisesRegex(ValueError, "lifetime"):
                    contract.validate([corrupted], contract.rulebook(), "client")
