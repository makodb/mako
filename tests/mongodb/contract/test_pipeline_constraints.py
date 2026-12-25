import unittest
from collections import Counter

import contract
import operator_usage
import reference_findings
import run
from mongo80 import find_constraints, operator_trials as trials, pipeline_constraints as cases, stable_client
from mongo80.terms import Kind, Number, OneOf, Violation, check, same_pattern


class PipelineConstraints(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.cases(driver=False))
        cls.client = list(stable_client.ordinary(trials.monitored(h) for h in cases.cases(driver=True)))

    def test_only_the_second_stage_changes_and_the_item_keeps_its_own_code(self):
        names, codes = Counter(), Counter()
        for origin, wire, client in zip(find_constraints.cases(driver=False), self.raw, self.client, strict=True):
            seed, control, rejected, read = wire.steps
            subject = rejected.subject
            self.assertEqual(subject, client.steps[2].subject)
            self.assertEqual(wire.name, subject.name)
            self.assertEqual(client.name, "driver-" + subject.name)
            self.assertEqual(seed.request["documents"][0]["attempt"], 0)
            self.assertIn(cases.RULE, rejected.rules)
            self.assertNotIn("query.sort", rejected.rules)
            self.assertIn(cases.PRESERVED, read.rules)
            self.assertIn(cases.CLIENT, client.steps[-1].rules)
            self.assertEqual([s.command for s in wire.steps], ["insert", "update", "update", "find"])
            for step, original in zip((control, rejected), origin.steps[1:3], strict=True):
                self.assertTrue(same_pattern(step.request["updates"], [cases.operation(original.request["projection"])]))
            self.assertFalse(same_pattern(control.request, rejected.request))
            for step in (control, rejected, *client.steps[1:3]):
                (cmd, body, _), = operator_usage.commands(step)
                self.assertIn(("expression", subject.operator), set(operator_usage.command(cmd, body)))
            self.assertEqual(control.expect.fields["nModified"], Number(1, True))
            self.assertEqual(rejected.expect.fields["nModified"], Number(0, True))
            item, = rejected.expect.fields["writeErrors"]
            self.assertEqual(item.fields["index"], Number(0, True))
            code = item.fields["code"]
            self.assertEqual(code, origin.steps[2].expect.fields["code"])
            self.assertIs(client.steps[2].expect.fields["success"], True)
            self.assertTrue(same_pattern(client.steps[2].expect.fields["reply"], rejected.expect))
            after, = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(after["attempt"], 1)
            self.assertTrue(origin.steps[1].request["projection"].keys() <= after.keys())
            names[subject.operator] += 1
            codes[type(code)] += 1
        self.assertEqual((len(names), names.total()), (151, 429))
        self.assertEqual(codes, {Kind: 200, int: 185, OneOf: 44})

    def test_rejects_wrong_error_channel_and_a_persisted_prefix(self):
        wire = next(p for p in self.raw if p.name.endswith("_dateFromString_zone"))
        expected = wire.steps[2].expect
        row, = wire.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertTrue(run.independent_tail(wire, 3))
        self.assertFalse(run.independent_tail(wire, 2))
        for reply in ({"ok": 0, "code": 241, "errmsg": "error"},
                      {"ok": 1, "n": 1, "nModified": 1},
                      {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [{"index": 1, "code": 241, "errmsg": "error"}]}):
            with self.assertRaises(Violation):
                check(expected, reply, {})
        with self.assertRaises(Violation):
            check(row, dict(row, attempt=2), {})

    def test_separate_readback_topic_and_incomplete_evidence(self):
        wire = next(p for p in self.raw if p.name.endswith("_dateFromString_zone"))
        client = next(p for p in self.client if p.name == "driver-" + wire.name)
        rules = contract.rulebook()
        for plan in (wire, client):
            for step, title in zip(plan.steps[-2:], ("Repeated time zone", "State after a second pipeline assignment"),
                                   strict=True):
                self.assertEqual(reference_findings.classify(plan.name, step.rules, rules)[0], title)
            records = [(step, not (history is plan and index == 4), {"history": history.name, "step": index})
                       for history in (wire, client) for index, step in enumerate(history.steps, 1)]
            audit = operator_usage.audit(records)["constraints"]
            self.assertEqual(audit["roles"]["expression"]["passedBoth"], 0)
