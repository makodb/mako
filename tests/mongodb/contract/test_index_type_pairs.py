from copy import deepcopy
from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import index_option_pairs as cases, stable_client
from mongo80.terms import Long, Violation, check


ID = {"v": 2, "key": {"_id": 1}, "name": "_id_"}
SECOND = {"v": 2, "name": "by_score", "key": {"score": 1}}


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class IndexTypeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_build_drop_and_list_contrasts_cover_all_rows(self):
        _, manual = ledger.options(self.raw)
        index = option_evidence.planned({k: manual[k] for k in ("createIndexes", "dropIndexes", "listIndexes")},
                                        self.raw)
        self.assertEqual((index["cells"], index["distinct"]), (29, 29))
        self.assertEqual(index["totals"]["typePair"]["planned"], 26)
        for row in index["options"]:
            if row["path"] == "comment":
                self.assertNotIn("invalidType", row)
                self.assertEqual(row["accepted"]["planned"], 2)
            else:
                self.assertEqual(row["typePair"]["planned"], 1)
                example = row["typePair"]["example"]
                self.assertEqual((example["step"], example["control"]), (2, 4))

    def test_topology_and_one_change_in_the_monitored_request(self):
        self.assertEqual(len(self.raw), 29)
        for raw, client in zip(self.raw, self.client, strict=True):
            self.assertEqual(raw.profile, "replica" if raw.name.endswith("_commitQuorum") else "standalone")
            self.assertEqual(client.name, "driver-" + raw.name)
            self.assertEqual(client.profile, raw.profile)
            path = raw.steps[1].invalid_type
            for step, call in zip(raw.steps, client.steps, strict=True):
                self.assertIn("client.index_pair", call.rules)
                self.assertEqual(call.command, step.command)
                self.assertEqual(call.expect.fields["success"], not step.invalid_type)
                self.assertEqual(call.request["database"], "contract")
                self.assertNotEqual(step.request[step.command], call.request["command"][step.command])
            first, second = (client.steps[n].request["command"] for n in (1, 3))
            if path:
                self.assertTrue(option_evidence.only_change(first, second, path))
            else:
                self.assertIsInstance(first["comment"], dict)
                self.assertIsInstance(second["comment"], str)

    def test_catalog_both_before_and_after_creation_or_removal(self):
        for verb, path in (("createIndexes", "indexes"), ("dropIndexes", "index")):
            _, _, before, _, after = cases.history(verb, path, driver=False).steps
            absent, present = (before, after) if verb == "createIndexes" else (after, before)
            check(batch(absent), [ID], {})
            check(batch(present), [SECOND, ID], {})
            for step, wrong in ((absent, [ID, SECOND]), (present, [ID]), (present, [ID, ID]),
                                (present, [ID, {**SECOND, "ns": "contract.x"}])):
                with self.assertRaises(Violation):
                    check(batch(step), wrong, {})
            ns = "contract." + present.request["listIndexes"]
            with self.assertRaises(Violation):
                check(present.expect, {"ok": 1, "cursor": {"firstBatch": [ID, SECOND], "ns": ns, "id": Long(8)}}, {})

    def test_text_geo_and_collation_normalization(self):
        for field, extra in (("coarsestIndexedLevel", {}), ("min", {"min": -100.0, "max": 100.0}),
                             ("weights", {"key": {"_fts": "text", "_ftsx": 1}}),
                             ("collation", {"collation": cases.catalog.FRENCH})):
            path = "indexes[]." + field
            plan = cases.history("createIndexes", path, driver=False)
            spec = {"v": 2, **cases.definition(path), **extra}
            expected = batch(plan.steps[-1])
            check(expected, [ID, spec], {})
            wrong = deepcopy(spec)
            del wrong[field]
            with self.assertRaises(Violation):
                check(expected, [ID, wrong], {})
            if field == "weights":
                with self.assertRaises(Violation):
                    check(expected, [ID, {**spec, "key": {"_ftsx": 1, "_fts": "text"}}], {})

    def test_no_substituted_suffix_can_run(self):
        for group in (self.raw, self.client):
            plan = group[0]
            self.assertFalse(run.independent_tail(plan, 1))
            self.assertTrue(run.independent_tail(plan, 2))
            broken = replace(plan, steps=plan.steps[:4] + (plan.steps[2],))
            self.assertFalse(run.independent_tail(broken, 2))
