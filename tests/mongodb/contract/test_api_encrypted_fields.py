import unittest

from mongo80 import api_encrypted_fields as m
from mongo80.terms import Violation, check, same_pattern
import run
import sources
import strict_fields


class StrictEncryptedFields(unittest.TestCase):
    def test_required_field_and_each_optional_sibling(self):
        roots = strict_fields.roots(strict_fields.inventory(sources.rows("declarations")), {"create"})
        paths = {p.split(".")[1] for _, p in roots if p.startswith("encryptedFields.")}
        self.assertEqual(paths, {*m.STATES, "fields"})
        trials = dict(m.trials())
        self.assertEqual(len(trials), 9)
        self.assertEqual(trials["missing"], {})
        self.assertEqual(trials["fields"], {"fields": []})
        self.assertTrue(trials["declaration"]["fields"])
        for key, value in m.STATES.items():
            self.assertEqual(list(trials[key]), [key, "fields"])
            self.assertEqual(trials[key], {key: value, "fields": []})
            self.assertEqual(trials[key + "_alone"], {key: value})

    def test_missing_and_strict_are_distinct_requirements(self):
        for h in m.histories(driver=False):
            _, trial, before, good, after = h.steps
            schema = trial.request["encryptedFields"]
            self.assertTrue(same_pattern({k: v for k, v in trial.request.items() if k != "encryptedFields"},
                                         good.request))
            self.assertEqual(trial.expect.fields["code"], 323 if "fields" in schema else 40414)
            if schema and "fields" not in schema:
                self.assertEqual(trial.review.rule, m.FIRST)
                self.assertEqual(trial.review.expect.fields["code"], 323)
                with self.assertRaises(Violation):
                    check(trial.expect, {"ok": 0., "code": 323, "codeName": "APIStrictError", "errmsg": "x"}, {})
            else:
                self.assertIsNone(trial.review)
            self.assertTrue(run.independent_tail(h, 2))

    def test_no_unexpected_state_collection(self):
        h = next(m.histories(driver=True))
        _, initial, trial, before, good, after = h.steps
        self.assertTrue(same_pattern(initial, before))
        self.assertEqual(trial.expect.fields["error"].fields["code"], 323)
        self.assertTrue(trial.expect.fields["events"][0]["command"].fields["apiStrict"])
        row = {"name": m.qe.RECORDS, "type": "collection", "options": {}}
        for step, rows in ((before, []), (after, [row])):
            batch = step.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            check(batch, rows, {})
            with self.assertRaises(Violation):
                check(batch, [*rows, {**row, "name": "extra"}], {})
