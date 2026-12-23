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

    def test_only_the_first_build_can_report_collection_creation(self):
        for profile in ("standalone", "replica"):
            plan = ir.implicit(profile)
            self.assertEqual(profile, plan.profile)
            first, second, repeated = [s for s in plan.steps if s.command == "createIndexes"]
            flag = "createdCollectionAutomatically"
            fields = {"ok": 1, "numIndexesBefore": 1, "numIndexesAfter": 2}
            check(first.expect, {**fields, flag: True}, {})
            for changes in ({}, {flag: False}, {flag: 1}, {flag: True, "numIndexesBefore": 0},
                            {flag: True, "numIndexesAfter": 1}, {flag: True, "note": "already exists"}):
                with self.assertRaises(Violation):
                    check(first.expect, {**fields, **changes}, {})
            existing = {"ok": 1, "numIndexesBefore": 2, "numIndexesAfter": 3}
            check(second.expect, existing, {})
            check(second.expect, {**existing, flag: False}, {})
            with self.assertRaises(Violation):
                check(second.expect, {**existing, flag: True}, {})
            unchanged = {**existing, "numIndexesBefore": 3}
            with self.assertRaises(Violation):
                check(repeated.expect, unchanged, {})
            check(repeated.expect, dict(unchanged, note="already exists"), {})
