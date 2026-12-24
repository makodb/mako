"""Protect the exact replay data, namespace ownership and catalog checks."""

from dataclasses import replace
import unittest

import contract
from mongo80 import catalog_storage as storage, declared_storage as cases, oplog_replay as replay
from mongo80.terms import Binary, Long, Number, Violation, check, same_pattern


class StorageDeclarations(unittest.TestCase):
    def test_record_id_option_is_durable_across_a_rejected_collmod(self):
        plan = cases.record_ids()
        self.assertEqual(plan.profile, storage.PROFILE)
        for i in (1, 6):
            self.assertEqual(plan.steps[i].request[storage.FIELD], Binary(b"wrong"))
            self.assertEqual(plan.steps[i].expect.fields["ok"], Number(0))
        self.assertTrue(same_pattern(plan.steps[4], plan.steps[7]))
        self.assertFalse(same_pattern(plan.steps[4], plan.steps[10]))
        self.assertTrue(same_pattern(plan.steps[8], plan.steps[-1]))

    def test_cannot_substitute_a_new_uuid_or_clear_the_flag_early(self):
        uuid = Binary(bytes(16), 4)
        other = Binary(bytes(range(16)), 4)
        env = {"temp": uuid}
        plan = cases.temporary(False)
        preserved = plan.steps[3].expect
        namespace = plan.steps[3].request["$db"] + ".$cmd.listCollections"
        for current, options in ((uuid, {}), (other, {"temp": True})):
            entry = {"name": "stage", "options": options, "info": {"uuid": current}}
            with self.assertRaises(Violation):
                check(preserved, {"ok": 1, "cursor": {"ns": namespace, "id": Long(0), "firstBatch": [entry]}}, env)
        entry = {"name": "stage", "options": {"temp": True}, "info": {"uuid": uuid}}
        check(preserved, {"ok": 1, "cursor": {"ns": namespace, "id": Long(0), "firstBatch": [entry]}}, env)
        self.assertFalse(same_pattern(plan.steps[-1].expect, cases.temporary(True).steps[-1].expect))

    def test_a_well_typed_removed_field_remains_an_error(self):
        plan = cases.replay_options("preCondition")
        _, bad, first, typed, second, valid, after = plan.steps
        self.assertEqual(bad.request["preCondition"], Binary(b"wrong"))
        self.assertEqual(typed.expect.fields["code"], Number(6711600, True))
        self.assertEqual(typed.request, {**valid.request, "preCondition": []})
        self.assertTrue(same_pattern(first, second))
        self.assertEqual(first.expect.fields["cursor"].fields["firstBatch"], [replay.FIRST])
        self.assertEqual(len(after.expect.fields["cursor"].fields["firstBatch"]), 2)

    def test_no_retargeting_of_an_oplog_entry(self):
        plan = cases.replay_options("alwaysUpsert")
        seed, first, *rest = plan.steps
        a, b = first.request["applyOps"]
        request = {**first.request, "applyOps": [{**a, "ns": "unrelated.rows"}, b]}
        altered = replace(plan, steps=(seed, replace(first, request=request), *rest))
        with self.assertRaisesRegex(ValueError, "unregistered storage"):
            contract.validate([altered], {})
