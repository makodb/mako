import unittest

from mongo80 import key_vault as v, provider_lookup as p
from mongo80.terms import Long, Violation, check
import driver
import published_classic_providers as published
import sources


class ProviderLookupTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_both_contexts_and_reads_use_the_exact_published_selector(self):
        plans = {plan.name: plan for plan in p.histories(self.inputs)}
        cases = list(published.cases(self.inputs))
        self.assertEqual(len(plans), 10)
        self.assertCountEqual(plans, [case["explicitHistory"] for case in cases])
        for case in cases:
            operation, = case["operations"]
            _, _, empty, before, insert, full, after = plans[case["explicitHistory"]].steps
            initial, vault = case["initialData"]
            docs = v.decoded(vault["documents"])
            self.assertEqual(insert.request["command"]["documents"], docs)
            args = operation["arguments"]
            value = "string0"
            if operation["name"] == "encrypt":
                alias = args["opts"]["keyAltName"]
                ids, names = [], [alias]
                self.assertEqual(full.request["alias"], {"keyAltName": alias})
                self.assertEqual(full.request["algorithm"], args["opts"]["algorithm"])
                self.assertEqual(value, args["value"])
                key, = [k for k in docs if alias in k[v.NAMES]]
            else:
                schema = initial["createOptions"]["validator"]["$jsonSchema"]
                field, = set(args["document"]) - {"_id"}
                spec = schema["properties"][field]["encrypt"]
                ids, names = v.decoded(spec["keyId"]), []
                self.assertEqual(full.request["id"], ids[0])
                self.assertEqual(full.request["algorithm"], spec["algorithm"])
                self.assertEqual(value, args["document"][field])
                key, = [k for k in docs if k["_id"] == ids[0]]
            self.assertEqual(full.request["message"], {"v": value})
            self.assertEqual(full.request, dict(empty.request, key=key))
            self.assertEqual(full.expect.fields["provider"], key["masterKey"]["provider"])
            predicate = {"$or": [{"_id": {"$in": ids}}, {v.NAMES: {"$in": names}}]}
            for direct, read, rows in ((empty, before, []), (full, after, [key])):
                self.assertIsNone(direct.command)
                self.assertEqual(direct.expect.fields["events"], [])
                self.assertEqual(direct.expect.fields["initialState"], 3)
                self.assertEqual(direct.expect.fields["filter"], predicate)
                self.assertEqual(read.request["command"], {"find": v.COLL, "filter": predicate, **v.RC})
                batch = read.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                check(batch, rows, {})
                with self.assertRaises(Violation):
                    check(batch, [*rows, key], {})

    def test_missing_key_and_service_wait_are_distinct(self):
        plans = [p.Selection(p.AWS, i).program(self.inputs) for i in (0, 1)]
        self.assertEqual([plan.steps[-2].request["providers"]["aws"]["sessionToken"] for plan in plans],
                         ["fixture-sessionToken", "bad"])
        for plan in plans:
            missing, pending = plan.steps[2], plan.steps[5]
            self.assertEqual(missing.expect.fields["state"], 0)
            self.assertEqual(pending.expect.fields["state"], 4)
            self.assertEqual(pending.expect.fields["endpoint"], "kms.us-east-1.amazonaws.com:443")
            fields = {**pending.expect.fields, "needed": Long(1)}
            check(pending.expect, fields, {})
            with self.assertRaises(Violation):
                check(pending.expect, dict(fields, more=True), {})
            with self.assertRaises(Violation):
                check(missing.expect, fields, {})

    def test_no_substituted_key_material(self):
        plan = p.Selection("kmipKMS", 1).program(self.inputs)
        plan.steps[5].request["key"] = plan.steps[4].request["command"]["documents"][0]
        with self.assertRaises(ValueError):
            driver.live_encryption("unused", 23417, plan, {})
