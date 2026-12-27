from copy import deepcopy
from dataclasses import replace
import unittest

from mongo80 import api_catalog_fields as m
from mongo80.terms import Violation, check, same_pattern
import run
import sources
import strict_fields


class StrictCatalog(unittest.TestCase):
    def test_exact_one_field_delta_and_both_catalog_reads(self):
        declared = strict_fields.inventory(sources.rows("declarations"))
        names = {"create", "collMod", "createIndexes", "drop", "dropIndexes"}
        roots = {(cmd, p) for cmd, p in strict_fields.roots(declared, names)
                 if not p.startswith("encryptedFields.")}
        self.assertEqual(len(roots), 24)
        for driver in (False, True):
            pairs = []
            for h in m.histories(driver=driver):
                i, = [i for i, s in enumerate(h.steps) if
                      (s.expect.fields.get("success") is False if driver else m.TEST in s.rules)]
                trial, before, good, after = h.steps[i:i + 4]
                body, control = [deepcopy(s.request["command"] if driver else s.request) for s in (trial, good)]
                candidates = []
                for path, value in m.FIELDS[trial.command].items():
                    parent, _, key = path.rpartition(".")
                    target = body.get(parent, {}) if parent else body
                    if key in target and same_pattern(target[key], value):
                        candidates.append(path)
                        del target[key]
                path, = candidates
                pairs.append((trial.command, path))
                self.assertTrue(same_pattern(body, control))
                self.assertTrue(same_pattern(before.request, after.request))
                self.assertFalse(same_pattern(before.expect, after.expect))
                if driver:
                    self.assertNotIn("apiVersion", body)
                    self.assertTrue(trial.expect.fields["events"][0]["command"].fields["apiStrict"])
                    self.assertEqual(trial.expect.fields["error"].fields["code"], 323)
            self.assertCountEqual(pairs, roots)

    def test_a_changed_index_after_rejection_fails_the_witness(self):
        h = m.history("collMod", "index.unique", driver=False)
        _, _, trial, before, good, after, rows = h.steps
        images = [s.expect.fields["cursor"].fields["firstBatch"] for s in (before, after)]
        initial = [{"name": "_id_", "key": {"_id": 1}}, m.INDEX]
        hidden = [initial[0], {**m.INDEX, "hidden": True}]
        check(images[0], initial, {})
        check(images[1], hidden, {})
        for bad in (hidden, [initial[0], {**m.INDEX, "unique": True}]):
            with self.assertRaises(Violation):
                check(images[0], bad, {})
        self.assertTrue(run.independent_tail(h, 3))
        self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:-2], before, rows)), 3))

    def test_bucket_granularity_control_changes_span(self):
        h = m.history("collMod", "timeseries.bucketRoundingSeconds", driver=False)
        _, trial, before, good, after = h.steps
        self.assertEqual(good.request["timeseries"], {"granularity": "minutes"})
        self.assertEqual(trial.request["timeseries"]["bucketRoundingSeconds"], 60)
        for step, span in ((before, 3600), (after, 86400)):
            series = step.expect.fields["cursor"].fields["firstBatch"][0].fields["options"].fields["timeseries"]
            self.assertEqual(series.fields["bucketMaxSpanSeconds"], m.Number(span, True))
