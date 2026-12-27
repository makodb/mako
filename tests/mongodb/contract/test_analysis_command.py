from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import option_evidence
from mongo80 import analysis_command as model, shard_analysis
from mongo80.terms import Long, Step, Violation, check


class AnalyzeCommand(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p for p in contract.compile_plans(model.SUITE)}

    def test_command_namespace_and_client_event(self):
        self.assertEqual(list(self.cases.values()), [*model.histories(), *model.clients()])
        self.assertFalse(set(self.cases).intersection(p.name for p in shard_analysis.histories()))
        for plan in self.cases.values():
            for step in plan.steps:
                if step.command != "analyzeShardKey":
                    continue
                if type(step) is Step:
                    request = step.request
                    self.assertEqual(request["$db"], "admin")
                    self.assertEqual(request["analyzeShardKey"], plan.steps[-1].request["$db"] + ".items")
                else:
                    self.assertEqual(step.request["api"], "mongoc_client_command_simple")
                    self.assertEqual(step.request["database"], "admin")
                    request = step.request["command"]
                    self.assertEqual(request["analyzeShardKey"], "contract.c_analysis_command")
                    event, = step.expect.fields["events"]
                    self.assertEqual(event["command"].fields["$readPreference"], {"mode": "primaryPreferred"})
                self.assertEqual(next(iter(request)), "analyzeShardKey")
                self.assertEqual(len(request["key"]), 1)
                self.assertFalse({"opts", "shardKey"}.intersection(request))

    def test_correct_only_one_input_before_measuring_the_population(self):
        for label, path in (("bad_bool", "keyCharacteristics"), ("bad_rate", "sampleRate"),
                            ("zero_size", "sampleSize")):
            bad, before, valid, after = self.cases["analyze_wire_" + label].steps[-4:]
            self.assertTrue(option_evidence.only_change(bad.request, valid.request, path))
            self.assertTrue(set(model.OUTPUT) <= set(bad.expect.absent))
            self.assertIn("keyCharacteristics", valid.expect.fields)
            self.assertEqual(before.request, after.request)
            self.assertEqual(before.expect, after.expect)

    def test_complete_population_and_widths_are_required(self):
        step = self.cases["analyze_wire_repeated"].steps[2]
        top = [{"value": {"code": k}, "frequency": Long(10 - k)} for k in range(5)]
        data = {"numDocsTotal": Long(55), "numDocsSampled": Long(55), "numDistinctValues": Long(10),
                "isUnique": False, "avgDocSizeBytes": Long(28), "mostCommonValues": top,
                "monotonicity": {"type": "monotonic", "recordIdCorrelationCoefficient": 1.0}}
        reply = {"ok": 1.0, "keyCharacteristics": data}
        check(step.expect, reply, {})
        for field, value in (("numDocsTotal", 55), ("numDocsSampled", Long(54)), ("numDistinctValues", 10),
                             ("monotonicity", {"type": "monotonic"}),
                             ("monotonicity", {"type": "unknown", "recordIdCorrelationCoefficient": 0.0}),
                             ("mostCommonValues", list(reversed(top))),
                             ("isUnique", 0), ("avgDocSizeBytes", 28), ("avgDocSizeBytes", Long(0)),
                             ("mostCommonValues", [{**top[0], "frequency": 10}, *top[1:]]),
                             ("mostCommonValues", [{**top[0], "value": {"code": Long(0)}}, *top[1:]])):
            with self.subTest(field=field), self.assertRaises(Violation):
                check(step.expect, {**reply, "keyCharacteristics": {**data, field: value}}, {})
        for unexpected in ("readDistribution", "writeDistribution", "writeErrors"):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, unexpected: {}}, {})

    def test_no_sampled_queries_and_default_families(self):
        plan = self.cases["analyze_wire_distribution"]
        both, distribution, explicit = plan.steps[1::2]
        self.assertEqual(both.expect, explicit.expect)
        self.assertTrue(set(model.OUTPUT).issubset(both.expect.fields))
        read = {"sampleSize": dict.fromkeys(("total", "count", "aggregate", "distinct", "find"), Long(0))}
        write = {"sampleSize": dict.fromkeys(("total", "update", "delete", "findAndModify"), Long(0))}
        reply = {"ok": 1, "readDistribution": read, "writeDistribution": write}
        check(distribution.expect, reply, {})
        for change in ({"keyCharacteristics": {}}, {"readDistribution": {}}, {"writeDistribution": None},
                       {"readDistribution": {**read, "percentageOfScatterGatherReads": 0.0}},
                       {"writeDistribution": {"sampleSize": {**write["sampleSize"], "update": Long(1)}}}):
            with self.assertRaises(Violation):
                check(distribution.expect, {**reply, **change}, {})

    def test_rejections_are_specific_and_followed_by_state_checks(self):
        for name, code in (("unsupported", 20), ("missing", 20), ("sparse", 20), ("partial", 20),
                           ("both", 72), ("no_metrics", 72), ("negative_size", 2), ("bad_rate", 14)):
            plan = self.cases["analyze_wire_" + name]
            self.assertEqual(plan.steps[-1].command, "find")
            failed = plan.steps[2].expect
            reply = {"ok": 0, "errmsg": "invalid input", "code": code}
            check(failed, reply, {})
            for change in ({"ok": 1}, {"code": False}, {"errmsg": ""}, {"keyCharacteristics": {}}):
                with self.assertRaises(Violation):
                    check(failed, {**reply, **change}, {})
            if code in (20, 72):
                with self.assertRaises(Violation):
                    check(failed, {**reply, "code": 2}, {})

    def test_cannot_transplant_measurement_or_change_request_types(self):
        ref = self.cases["analyze_wire_repeated"]
        plan = deepcopy(ref)
        plan.steps[2].request["keyCharacteristics"] = 1
        self.assertEqual(plan, ref)
        for unknown in (plan, replace(ref, steps=ref.steps[:-1]), replace(ref, profile="standalone")):
            with self.assertRaisesRegex(ValueError, "invalid collection method"):
                contract.validate([unknown], contract.rulebook())
