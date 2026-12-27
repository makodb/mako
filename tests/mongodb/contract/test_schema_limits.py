from dataclasses import replace
import unittest

import contract
from mongo80 import schema_limits as cases, stable_client
from mongo80.terms import Binary, Long, Number, Violation, check


class SchemaLimits(unittest.TestCase):
    def test_omitted_endpoints_are_examined_with_and_without_the_manual_restriction(self):
        raw = tuple(cases.histories(driver=False))
        calls = tuple(stable_client.ordinary(cases.histories(driver=True)))
        self.assertEqual(len(raw), 8)
        for plan, client in zip(raw[:4], calls[:4], strict=True):
            step = plan.steps[1]
            fields, = step.request["encryptedFields"]["fields"]
            queries = fields["queries"]
            query = queries[0] if type(queries) is list else queries
            self.assertEqual(set(query), {"queryType", "sparsity", "contention", "trimFactor"})
            self.assertIs(type(query["sparsity"]), Long)
            self.assertEqual(step.review.rule, "qe.required_bounds")
            check(step.expect, {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(step.review.expect, {"ok": 1}, {})
            call = client.steps[1]
            self.assertTrue(contract.independent_review(call))
            self.assertFalse(contract.independent_review(replace(call, rules=("client.monitor",))))
            self.assertEqual(call.expect.fields["events"], call.review.expect.fields["events"])
            self.assertEqual(call.review.expect.fields["reply"].fields["code"].name,
                             call.review.expect.fields["error"].fields["code"].name)

    def test_optional_field_also_has_an_independent_catalog_read(self):
        plan = next(p for p in cases.histories(driver=False) if p.name.endswith("_missing"))
        before, attempt, read = plan.steps
        self.assertEqual([s.command for s in plan.steps], ["listCollections", "create", "listCollections"])
        self.assertEqual(attempt.expect.fields["ok"], Number(0))
        self.assertEqual(attempt.review.expect.fields["ok"], Number(1))
        opts = attempt.request["encryptedFields"]
        field, = opts["fields"]
        self.assertEqual(set(field), {"keyId", "path"})
        row = {"name": "records", "type": "collection", "info": {"uuid": Binary(bytes(range(16)), 4)},
               "options": {"encryptedFields": {**cases.qe.STATES, **opts}}}
        value = {"ok": 1, "cursor": {"id": Long(0), "ns": "example.$cmd.listCollections", "firstBatch": [row]}}
        check(read.review.expect, value, {})
        with self.assertRaises(Violation):
            check(read.expect, value, {})
        for added in ({"queries": {}}, {"bsonType": "string"}):
            row["options"]["encryptedFields"]["fields"] = [{**field, **added}]
            with self.assertRaises(Violation):
                check(read.review.expect, value, {})

    def test_paths_and_synthetic_uuids(self):
        cases_by_name = {p.name.removeprefix(cases.PREFIX): p for p in cases.histories(driver=False)}
        for name, changed in (("identifier", "path"), ("repeated", "keyId")):
            bad = cases_by_name[name].steps[1].request["encryptedFields"]["fields"]
            good = cases_by_name[name].steps[-2].request["encryptedFields"]["fields"]
            self.assertEqual([k for a, b in zip(bad, good, strict=True) for k in a if a[k] != b[k]], [changed])
        fields = cases_by_name["unindexed"].steps[1].request["encryptedFields"]["fields"]
        for key in ("path", "keyId", "bsonType"):
            self.assertEqual(len({f[key] for f in fields}), 4)
        self.assertTrue(all("queries" not in f for f in fields))
