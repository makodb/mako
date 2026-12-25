import unittest

from mongo80 import key_vault as v, kms_master as m, qe_connect, rotation_failure as f
from mongo80.terms import Violation, check
import driver
import published_kms_rotation as published
import sources


class FailureTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("vault_keys")

    def test_same_key_filter_and_destination_without_transport(self):
        plans = {p.name: p for p in f.histories(self.inputs)}
        cases = [c for c in published.cases(self.inputs) if c.get("explicitCheck") == "rotationFailure"]
        self.assertEqual(len(plans), 3)
        self.assertCountEqual(plans, [c["explicitHistory"] for c in cases])
        for case in cases:
            plan = plans[case["explicitHistory"]]
            original = v.decoded(case["initialData"][0]["documents"])
            seed, = [s for s in plan.steps if s.command == "insert"]
            self.assertEqual(seed.request["command"]["documents"], original)
            options, = [s.request for s in plan.steps if s.request["api"].endswith("_set_kms_providers")]
            call, = [s for s in plan.steps if f.FAILURE in s.rules]
            ref = case["operations"][0]["arguments"]
            name = ref["opts"]["provider"]
            self.assertEqual(options["providers"][name], m.LABELS if name == "aws" else m.TOKEN_LABELS)
            self.assertEqual(set(options["providers"]), {"local", name})
            self.assertEqual(call.request["provider"], name)
            self.assertEqual(call.request["filter"], ref["filter"])
            endpoint = "keyVaultEndpoint" if name == "azure" else "endpoint"
            self.assertEqual(call.request["masterKey"][endpoint], qe_connect.ENDPOINT)
            fields = call.expect.fields
            self.assertEqual(len(fields["kmsCalls"]), 4)
            self.assertEqual([e["name"] for e in fields["events"]], ["find"])
            self.assertFalse(fields["clientEncryptionError"])
            self.assertTrue(fields["streamConnect"])
            check(fields["message"], "KMS: declined by fixture", {})
            after, = [s for s in plan.steps if f.VISIBLE in s.rules]
            rows = after.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            check(rows, original, {})
            with self.assertRaises(Violation):
                check(rows, [dict(original[0], masterKey={"provider": name})], {})

    def test_no_other_destinations(self):
        with self.assertRaises(ValueError):
            f.program(self.inputs, "unexpected")
        plan = f.program(self.inputs, "aws")
        attempt, = [s for s in plan.steps if f.FAILURE in s.rules]
        attempt.request["masterKey"]["endpoint"] = "invalid.example.test"
        with self.assertRaisesRegex(ValueError, "registered private replica"):
            driver.live_encryption("unused", 23417, plan, {})
