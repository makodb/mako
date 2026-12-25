import unittest

from mongo80 import timeout_vault as model
from mongo80.terms import Violation, check
import node_encryption
import sources
import timeout_cases
import timeout_vault_target as target


class VaultDeadlineTests(unittest.TestCase):
    def test_public_programs(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 9)
        for plan in plans:
            step, = plan.steps
            request = step.request
            self.assertEqual(request["timeoutMS"], 10)
            self.assertEqual(request["install"]["data"]["blockTimeMS"], 15)
            self.assertEqual(request["provider"], "local")
            self.assertNotIn("masterKey", request)
            self.assertEqual(step.expect["events"], request["install"]["data"]["failCommands"])
            for failure in ({"ready": False}, {"timeout": False}, {"events": []}, {"faults": 0}):
                with self.assertRaises(Violation):
                    check(step.expect, {**step.expect, **failure}, {})
            with self.assertRaises(ValueError):
                target.observe((1,), {**request, "provider": "unknown"}, object())

    def test_decryption_requires_new_vault_and_ciphertext(self):
        p = model.history(model.PROFILES[0], "decrypt")
        step, = p.steps
        rows = [{"history": p.name, "sample": step.expect}]
        passed = [(p.name, 1, step)]
        target.summarize(rows, [p], passed)
        for change in ({"reopened": False}, {"subtypes": [4]}, {"subtypes": [4, 0]}, {"raw": "unexpected"}):
            with self.assertRaises(ValueError):
                target.summarize([{"history": p.name, "sample": {**step.expect, **change}}], [p], passed)
        self.assertEqual([p["name"] for p in node_encryption.identity()],
                         ["mongodb-client-encryption", "node-addon-api"])

    def test_public_prose_numbers(self):
        rows = sources.rows("timeout_prose")
        self.assertEqual([len(r["histories"]) for r in rows], [1, 0, 9, 2, 5, 6, 3, 6, 10, 4, 1])
        self.assertEqual(rows[1]["requires"], "mongocryptd")
        self.assertEqual(rows[1]["absent"], ["maxTimeMS"])
        self.assertEqual({r["case"]: r["histories"] for r in rows},
                         {n: [p.name for p in group] for n, group in timeout_cases.programs().items()})
