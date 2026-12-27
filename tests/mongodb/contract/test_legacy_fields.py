import unittest

from mongo80 import legacy_fields as fields
from mongo80.terms import Violation, check


class LegacyFields(unittest.TestCase):
    def test_missing_and_wrong_runtime_variables_have_distinct_failures(self):
        for op in ("find", "aggregate", "update", "delete", "findAndModify"):
            plan = fields.constants(op)
            for index, step in enumerate(plan.steps[1:-1]):
                doc = step.request["runtimeConstants"]
                wrong = index < len(fields.WRONG)
                code = 14 if wrong else 40414
                if wrong:
                    self.assertEqual(len(doc), 5)
                    self.assertEqual(sum(v != doc[k] for k, v in {**fields.CONSTANTS, **fields.EXTRAS}.items()), 1)
                else:
                    self.assertEqual(len(doc), 1)
                check(step.expect, {"ok": 0, "code": code, "errmsg": "invalid"}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0, "code": 40414 if wrong else 14, "errmsg": "invalid"}, {})
            rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            with self.assertRaises(Violation):
                check(rows, [fields.TWO], {})

    def test_modify_has_no_cursor_and_exactly_one_effect(self):
        plan = fields.modify(0, False)
        expected = plan.steps[1].expect
        preimage = {"ok": 1, "value": fields.ONE, "lastErrorObject": {"n": 1, "updatedExisting": True}}
        check(expected, preimage, {})
        for extra in ({"cursor": {}}, {"value": fields.TWO}, {"lastErrorObject": {"n": 0}}):
            with self.assertRaises(Violation):
                check(expected, {**preimage, **extra}, {})
        with self.assertRaises(Violation):
            check(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"], [fields.ONE, fields.TWO], {})
