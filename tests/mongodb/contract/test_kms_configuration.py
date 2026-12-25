from dataclasses import replace
import unittest

import contract
from mongo80 import key_vault as v, kms_configuration as m
from mongo80.terms import Violation, check
import published_kms as source


class ConstructorTests(unittest.TestCase):
    def test_literal_and_substituted_provider_shapes(self):
        rows = [r for r in source.cases(None) if not r["operations"]]
        for mode, item in zip(m.CASES, rows, strict=True):
            sample = item["createEntities"][1]["clientEncryption"]["clientEncryptionOpts"]
            self.assertEqual(sample["keyVaultNamespace"], v.DB + "." + v.COLL)
            self.assertEqual(sample["kmsProviders"], m.declared(mode))
            h = m.program(mode)
            self.assertEqual(item["explicitHistory"], h.name)
            step, = [a for a in h.steps if "providers" in a.request]
            self.assertTrue(step.request["constructorOnly"])
            resolved = step.request["providers"]
            self.assertEqual(resolved.keys(), sample["kmsProviders"].keys())
            for provider, fields in sample["kmsProviders"].items():
                self.assertEqual(fields.keys(), resolved[provider].keys())
                for key, value in fields.items():
                    filled = resolved[provider][key]
                    self.assertIs(type(filled), str)
                    if isinstance(value, str):
                        self.assertEqual(filled, value)
                    else:
                        self.assertIn({"provider": provider, "field": key}, item["credentialSlots"])
            self.assertEqual([step.request["api"] for step in h.steps[-3:]],
                             [v.PREFIX + suffix for suffix in ("new", "opts_destroy", "destroy")])
            self.assertTrue(all(not step.expect.fields["events"] for step in h.steps))
            self.assertEqual(h.steps[-1].expect.fields["kmsCalls"], [])
            with self.assertRaises(Violation):
                check(h.steps[-1].expect, {"success": True, "events": [], "kmsCalls": [{}]}, {})

    def test_each_missing_dependency_rejects_construction(self):
        full = m.program("literal")
        complete, = [s for s in full.steps if s.request["api"] == v.PREFIX + "new"]
        for item, suffix in zip(m.MISSING, ("keyvault_client", "keyvault_namespace", "kms_providers"), strict=True):
            h = m.program("literal", item)
            self.assertNotIn(v.PREFIX + "opts_set_" + suffix, [s.request["api"] for s in h.steps])
            new, close = h.steps[-2:]
            self.assertEqual(close.request["api"], v.PREFIX + "opts_destroy")
            self.assertEqual(new.request["api"], complete.request["api"])
            text = ("KMS providers option required" if item == "providers"
                    else "Key vault client and namespace option required")
            error = {"success": False, "events": [], "invalidEncryptionArgument": True, "error": 1, "message": text}
            check(new.expect, error, {})
            for change in ({"invalidEncryptionArgument": False}, {"message": "different"}):
                with self.assertRaises(Violation):
                    check(new.expect, {**error, **change}, {})
            with self.assertRaises(Violation):
                check(complete.expect, error, {})

    def test_program_cannot_introduce_a_key_action_or_different_values(self):
        h = m.program("marked")
        op = next(step for step in h.steps if "constructorOnly" in step.request)
        fields = {**op.request["providers"], "local": {}}
        bad = replace(op, request={**op.request, "providers": fields})
        all_rules = contract.rulebook()
        rules = {r: all_rules[r] for r in (m.CONFIG, "client.qe_plain")}
        for steps in (tuple(bad if s is op else s for s in h.steps),
                      (*h.steps[:-1], v.call("create_datakey", m.CONFIG, provider="local"), h.steps[-1])):
            with self.assertRaisesRegex(ValueError, "unregistered Queryable Encryption program"):
                contract.validate([replace(h, steps=steps)], rules, "client")
