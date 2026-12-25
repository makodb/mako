from dataclasses import replace
import unittest

from mongo80 import api_stable_catalog as m
from mongo80.terms import Unsupported, Violation, check, same_pattern
import run


class StableCatalog(unittest.TestCase):
    def test_validation_is_distinct_from_api_versioning(self):
        for level in ("moderate", "strict"):
            for action in ("warn", "error"):
                plan = m.validator(level, action, driver=False)
                changes = [s for s in plan.steps if s.command == "update"]
                self.assertEqual(len(changes), 3)
                self.assertEqual("writeErrors" in changes[0].expect.fields, action == "error" and level == "strict")
                self.assertIn("writeErrors", changes[1].expect.fields)
                self.assertNotIn("writeErrors", changes[2].expect.fields)
                self.assertEqual("writeErrors" in plan.steps[3].expect.fields, action == "error")
                reads = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps if s.command == "find"]
                score = -10 if level == "strict" and action == "error" else -9
                check(reads[0], [m.ROWS[0], {"_id": 2, "score": score}], {})
                check(reads[1], [m.ROWS[0], {"_id": 2, "score": 20}], {})
                with self.assertRaises(Violation):
                    check(reads[1], m.ROWS, {})
        client = m.validator("strict", "error", driver=True)
        failure = client.steps[4].expect.fields
        self.assertTrue(failure["success"])
        self.assertIn("writeErrors", failure["reply"].fields)

    def test_view_edit_changes_one_field_and_one_result_at_a_time(self):
        plan = m.view(driver=False)
        create, edit, move = [s.request for s in plan.steps if s.command in ("create", "collMod")]
        self.assertEqual(create["viewOn"], edit["viewOn"])
        self.assertNotEqual(create["pipeline"], edit["pipeline"])
        self.assertEqual(move["pipeline"], edit["pipeline"])
        self.assertNotEqual(move["viewOn"], edit["viewOn"])
        reads = [s for s in plan.steps if s.request.get("find") == m.NAME]
        self.assertEqual(len(reads), 3)
        for s, row in zip(reads, (*m.ROWS, {"_id": 4, "score": -40}), strict=True):
            check(s.expect.fields["cursor"].fields["firstBatch"], [row], {})

    def test_collation_version_only_in_reply(self):
        h = m.locale("locale_defaults", m.collation_catalog.en(), driver=True)
        _, create, metadata, build, indexes = h.steps
        self.assertNotIn("version", create.request["command"]["collation"])
        fields = metadata.expect.fields["reply"].fields["cursor"].fields["firstBatch"][0].fields
        self.assertTrue(same_pattern(fields["options"].fields["collation"], m.collation_catalog.ENGLISH))
        for item in indexes.expect.fields["reply"].fields["cursor"].fields["firstBatch"].members:
            self.assertTrue(same_pattern(item.fields["collation"], m.collation_catalog.ENGLISH))
        with self.assertRaises(Unsupported):
            m.locale("version", m.collation_catalog.ENGLISH, driver=True)
        self.assertTrue(run.independent_tail(h, 3))
        self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 3))
