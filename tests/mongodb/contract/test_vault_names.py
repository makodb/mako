from dataclasses import replace
import unittest

import contract
from mongo80 import queryable, vault_names
from mongo80.terms import Violation, check


class VaultNames(unittest.TestCase):
    def test_focused_suite_requires_the_same_encryption_binary_as_its_parent(self):
        for suite in ("vault-names", "key-vault", "queryable"):
            self.assertTrue(contract.encryption_required(contract.compile_plans(suite)))
        self.assertFalse(contract.encryption_required([queryable.bootstrap()]))
        self.assertFalse(contract.encryption_required(contract.compile_plans("name-validation")))

    def test_initialization_fails_after_successful_option_assignment(self):
        plans = list(vault_names.histories())
        self.assertEqual(len(plans), 5)
        self.assertEqual(contract.compile_plans("vault-names"), [queryable.bootstrap(), *plans])
        for plan in plans:
            failures = [s for s in plan.steps if not s.expect.fields["success"]]
            failure, = failures
            value = {**failure.expect.fields, "error": 1, "message": 'database name invalid: contains "."'}
            check(failure.expect, value, {})
            for changes in ({"invalidNamespace": False}, {"message": "invalid provider"}, {"success": True},
                            {"events": [{"name": "find"}]}, {"error": 0}):
                with self.assertRaises(Violation):
                    check(failure.expect, {**value, **changes}, {})
            setting, = [s for s in plan.steps if s.request["api"].endswith("_set_keyvault_namespace")]
            self.assertLess(plan.steps.index(setting), plan.steps.index(failure))
            self.assertEqual(setting.request["database"], "keyvault.bad")
            self.assertTrue(setting.expect.fields["success"])

    def test_only_registered_bypass_and_local_provider_inputs(self):
        for plan in vault_names.histories():
            providers, = [s.request["providers"] for s in plan.steps if "providers" in s.request]
            self.assertEqual(set(providers), {"local"})
            self.assertEqual(providers["local"]["key"].data, bytes(96))
            if plan.name.endswith("-explicit"):
                continue
            bypass, = [s for s in plan.steps if "_set_bypass_" in s.request["api"]]
            key = "bypassQueryAnalysis" if plan.name.endswith("-query") else "bypassAutoEncryption"
            self.assertIs(bypass.request[key], True)
            weakened = replace(plan, steps=tuple(s for s in plan.steps if s != bypass))
            with self.assertRaises(ValueError):
                contract.validate([weakened], contract.rulebook(), "client")
