from copy import deepcopy
import unittest

import conditional
from mongo80 import classic_special as m, kms, queryable as q, rotation_failure, rotation_filters, vault_rotation
from mongo80.terms import Violation, check
import published_classic_providers as cloud
import published_classic_special as schemas
import sources


class ConditionalInventory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.vault = sources.rows("vault_keys")
        cls.cases = sources.rows("conditional")

    def test_every_remaining_conditional_case_and_site(self):
        rows, sites = sources.rows("unified"), sources.rows("assertions")
        summary = conditional.summarize(rows, sites, self.cases, self.inputs, self.vault)
        self.assertEqual((summary["cases"], summary["sites"], summary["remaining"]), (375, 1616, 0))
        self.assertEqual((sum(summary["explicit"].values()), summary["explicitHistories"]), (327, 171))
        self.assertEqual(summary["explicit"]["providerLookup"], 10)
        self.assertEqual(summary["explicit"]["rotationFailure"], 3)
        self.assertEqual(summary["explicit"]["rotationSelection"], 12)
        self.assertEqual(summary["explicit"]["dataKeyProvider"], 9)
        self.assertEqual(summary["explicit"]["commandClassification"], 1)
        self.assertEqual((summary["controlCases"], summary["controlOperations"], summary["controlHistories"]),
                         (48, 61, 39))
        for model, module, size in (("classic_provider", cloud, (10, 37)), ("classic_schema", schemas, (6, 16))):
            group = [r for r in self.cases if r["model"] == model]
            self.assertTrue(conditional.identical(group, list(module.cases(self.inputs))))
            self.assertEqual((len(group), sum(len(list(conditional.operation_sites(r))) for r in group)), size)
        with self.assertRaisesRegex(ValueError, "unmapped conditional"):
            extra = dict(rows[-1], suite="new", gate="conditional")
            extra.pop("history", None)
            conditional.summarize([*rows, extra], [*sites, {}], self.cases, self.inputs, self.vault)

    def test_local_references_require_unique_programs(self):
        programs = [*q.histories(self.inputs), kms.invalid_local(self.vault),
                    *vault_rotation.histories(self.vault), *rotation_filters.histories(self.vault),
                    *rotation_failure.histories(self.vault)]
        conditional.validate_references(self.cases, programs)
        for attr in ("explicitHistory", "controlHistory"):
            item = next(r for r in self.cases if attr in r)
            plan, = [p for p in programs if p.name == item[attr]]
            for altered in ([], [plan, plan]):
                with self.assertRaisesRegex(ValueError, "missing or ambiguous"):
                    conditional.validate_references([item], altered)

    def test_mapped_namespace_omits_metadata(self):
        absent, local, *_ = m.histories(self.inputs)
        for program, expected in ((absent, ["listCollections", "insert"]), (local, ["insert"])):
            step, = [s for s in program.steps if s.request["api"] == "mongoc_collection_insert_one"]
            self.assertIn(m.LOOKUP, step.rules)
            events = step.expect.fields["events"]
            self.assertEqual([event["name"] for event in events], expected)
            self.assertEqual(program.steps[-1].request["clientSlot"], 1)
        invalid = next(r for r in self.cases if r["suite"].endswith("localSchema.json") and r["testIndex"] == 1)
        self.assertEqual(invalid["operations"][0]["expectError"], {"isError": True, "errorContains": m.INVALID})
        self.assertNotIn("explicitHistory", invalid)

    def test_decoding_error_kind_and_lookup(self):
        _, _, ordinary, empty, missing = m.histories(self.inputs)
        self.assertEqual(ordinary.steps[-2].expect.fields["rows"][0][m.c.FIELD].subtype, 0)
        for i, plan in enumerate((empty, missing), 1):
            fields = plan.steps[-2].expect.fields
            self.assertFalse(fields["success"])
            self.assertEqual(fields["rows"], [])
            self.assertEqual(len(fields["events"]), i)
            check(fields["error"], {"clientEncryptionError": True, "message": m.ERRORS[i]}, {})
            with self.assertRaises(Violation):
                check(fields["error"], {"clientEncryptionError": False, "message": m.ERRORS[i]}, {})
            with self.assertRaises(Violation):
                check(fields["error"], {"clientEncryptionError": True, "message": m.ERRORS[3 - i]}, {})

    def test_cloud_requirements_and_fixture_integrity(self):
        rows = list(cloud.cases(self.inputs))
        self.assertTrue(all(r["explicitCheck"] == "providerLookup" and "controlHistory" not in r for r in rows))
        self.assertTrue(all(("explicitHistory" in r) != ("controlHistory" in r) for r in self.cases))
        self.assertEqual(sum("automaticQueryAnalysis" in r["requires"] for r in rows), 8)
        for provider in cloud.CLOUDS:
            auto, explicit = [r for r in rows if r["suite"].endswith(cloud.ACCESS + provider + ".json")]
            self.assertEqual(explicit["requires"], [provider])
            self.assertEqual(auto["outcome"][0]["documents"][0]["secret"], explicit["operations"][0]["expectResult"])
        for module, name in ((schemas, "classicSpecial"), (cloud, "classicProviders")):
            inputs = deepcopy(self.inputs)
            inputs[0][name].clear()
            with self.assertRaisesRegex(ValueError, "changed"):
                list(module.cases(inputs))
