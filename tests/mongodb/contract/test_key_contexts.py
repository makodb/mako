"""Provider lookup checks do not imply that any provider serviced a request."""

import unittest

import published_kms
import sources
from mongo80 import key_contexts as cases
from mongo80.client import ComparedCall
from mongo80.terms import Unsupported, Violation, check


class DataKeyProviders(unittest.TestCase):
    def test_nine_distinct_configurations(self):
        linked = {i["explicitHistory"]: i for i in sources.rows("conditional")
                  if i.get("explicitCheck") == "dataKeyProvider"}
        plans = list(cases.histories())
        self.assertEqual(len(plans), 9)
        self.assertEqual({p.name for p in plans}, set(linked))
        for plan in plans:
            case = linked[plan.name]
            args = case["operations"][0]["arguments"]
            provider = args["kmsProvider"]
            self.assertEqual(case["requires"], ["clientSideEncryption", provider])
            control, reject = plan.steps
            self.assertEqual(set(control.request["providers"]), {provider})
            for step in (control, reject):
                self.assertIsNone(step.command)
                self.assertEqual(step.expect.fields["events"], [])
                self.assertNotIn("command", step.request)
                self.assertEqual(step.request["api"], cases.API)
                self.assertNotIn(published_kms.AWS["key"], str(step))
                self.assertNotIn(published_kms.AZURE["keyVaultEndpoint"], str(step))
            master = control.request["master"]
            self.assertEqual(master["provider"], provider)
            changed = reject.request["master"]
            self.assertNotEqual(provider, changed["provider"])
            self.assertEqual(changed, {**master, "provider": changed["provider"]})
            self.assertEqual(reject.request, {**control.request, "master": changed})
            self.assertEqual(type(control) is ComparedCall, ":" in provider)
            with self.assertRaises(Violation):
                check(reject.expect, {"success": False, "events": [], "state": 0, "error": {
                    "type": 1, "message": "requested kms provider not configured: `" + provider + "`"}}, {})

    def test_base_spelling_and_checked_name_length(self):
        step, _ = cases.history("aws:name1").steps
        result = {"success": True, "events": [], "state": 4, "provider": "aws:name1",
                  "providerLength": 9, "endpoint": "kms.us-east-1.amazonaws.com:443", "needed": 1, "more": False}
        check(step.expect, result, {})
        with self.assertRaises(Violation):
            check(step.review.expect, result, {})
        base = {**result, "provider": "aws", "providerLength": 3}
        check(step.review.expect, base, {})
        for change in (base, {"providerLength": 3}, {"more": True}, {"needed": 0}, {"endpoint": "other"}):
            with self.assertRaises(Violation):
                check(step.expect, {**result, **change}, {})
        with self.assertRaises(Unsupported):
            cases.history("kmip:name1", True)
        with self.assertRaises(Unsupported):
            cases.history("other")
