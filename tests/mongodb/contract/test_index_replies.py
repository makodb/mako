import unittest

import declaration_coverage as fields
from mongo80 import index_replies as ir
from mongo80.terms import Violation, check


class IndexReplies(unittest.TestCase):
    def test_full_specification_survives_permutation_but_never_changes(self):
        _, _, plain, detailed, *_ = ir.ready("extra", ir.SECOND).steps
        first = {"name": "_id_", "key": {"_id": 1}, "v": 2}
        second = {**ir.SECOND, "v": 2, "extension": {"value": 42}}
        env = {}
        check(plain.expect.fields["cursor"].fields["firstBatch"], [first, second], env)
        expected = detailed.expect.fields["cursor"].fields["firstBatch"]
        check(expected, [{"spec": second}, {"spec": first}], env)
        for bad in ({"spec": second, "indexBuildInfo": {}}, {"spec": second, "buildUUID": None},
                    {"spec": {**second, "extension": {"value": 43}}}, {"spec": first}, second):
            with self.assertRaises(Violation):
                check(expected, [{"spec": first}, bad], env)
        self.assertEqual(fields.mention(expected, ("[]", "spec", "name")), fields.PRESENT)
        self.assertIsNone(fields.mention(expected, ("[]", "spec", "extension")))

    def test_prepare_transitions_differ_from_repeated_requests(self):
        changes = [s.expect for s in ir.prepare().steps if s.command == "collMod"]
        for step, before, after in zip(changes, (False, True, True, False), (True, True, False, False), strict=True):
            no_op = {"ok": 1}
            change = {**no_op, "prepareUnique_old": before, "prepareUnique_new": after}
            check(step, no_op if after == before else change, {})
            with self.assertRaises(Violation):
                check(step, change if after == before else no_op, {})
