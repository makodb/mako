from dataclasses import replace
import unittest

from mongo80 import diagnostic_values as controls
from mongo80.terms import Number, Violation, check
import option_evidence
import run


class DiagnosticValueTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(controls.histories(driver=False))

    def test_each_invalid_combination_is_one_flag_from_two_valid_combinations(self):
        fields = set()
        for plan, (a, b) in zip(self.raw[:-1], controls.CONFLICTS, strict=True):
            left, both, right = [s for s in plan.steps if s.command == "validate"]
            self.assertEqual([s.expect.fields["ok"] for s in (left, both, right)],
                             [Number(1), Number(0), Number(1)])
            for other, key in ((left, b), (right, a)):
                self.assertTrue(option_evidence.only_change(other.request, both.request, key))
                self.assertIs(other.request[key], False)
                self.assertIs(both.request[key], True)
                fields.add(key)
            self.assertEqual([s.command for s in plan.steps[-3:]], ["listCollections", "find", "listIndexes"])
        self.assertEqual(fields, {"full", "metadata", "repair", "checkBSONConformance"})

    def test_nonstring_names_fail_without_partial_membership(self):
        plan = self.raw[-1]
        first = plan.steps[4]
        for i, invalid in enumerate((7, None, {"name": "other"}, ["other"])):
            bad, good = plan.steps[5 + 2 * i:7 + 2 * i]
            self.assertTrue(option_evidence.only_change(bad.request, good.request, "collections"))
            self.assertEqual(bad.request["collections"], ["base", invalid])
            self.assertEqual(good.request, first.request)
            error = {"ok": 0, "code": 2, "errmsg": "example"}
            check(bad.expect, error, {})
            for extra in ({"code": 0}, {"collections": {}}, {"md5": "value"}, {"uuids": {}}):
                with self.assertRaises(Violation):
                    check(bad.expect, {**error, **extra}, {})

    def test_driver_retains_calls_and_continuation_is_bound_to_setup(self):
        for wire, client in zip(self.raw, controls.histories(driver=True), strict=True):
            self.assertEqual([s.command for s in wire.steps], [s.command for s in client.steps])
            bad = next(i for i, s in enumerate(wire.steps, 1) if s.expect.fields["ok"] == Number(0))
            self.assertFalse(client.steps[bad - 1].expect.fields["success"])
            self.assertFalse(run.independent_tail(wire, 2))
            self.assertTrue(run.independent_tail(wire, bad))
            step = replace(wire.steps[0], request={"ping": 1})
            self.assertFalse(run.independent_tail(replace(wire, steps=(step, *wire.steps[1:])), bad))
