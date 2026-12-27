import unittest

from mongo80 import kms
import conditional
import published_kms as audit
import sources


class ProviderConditions(unittest.TestCase):
    def test_published_cases_and_placeholders(self):
        rows = [item for item in sources.rows("conditional") if item["model"] == "kms_options"]
        self.assertEqual(rows, list(audit.cases(None)))
        self.assertEqual(len(rows), 15)
        self.assertEqual(sum(len(list(conditional.operation_sites(item))) for item in rows), 33)
        literal, mixed, marked = [item for item in rows if not item["operations"]]
        self.assertEqual([len(t["credentialSlots"]) for t in (literal, mixed, marked)], [0, 4, 9])
        self.assertTrue(all(item["explicitCheck"] == "configuration" for item in (literal, mixed, marked)))

    def test_preserve_empty_literal_missing_and_named(self):
        fields = {"azure": {}, "aws:name1": {"accessKeyId": kms.PLACEHOLDER},
                  "aws:name2": {"accessKeyId": "literal", "secretAccessKey": kms.PLACEHOLDER}}
        first = ("aws:name1", "accessKeyId")
        second = ("aws:name2", "secretAccessKey")
        with self.assertRaises(ValueError):
            kms.substitute(fields, {first: "one"})
        result = kms.substitute(fields, {first: "one", second: "two", ("azure", "tenantId"): "unused"})
        self.assertEqual(result, {"azure": {}, "aws:name1": {"accessKeyId": "one"},
                                  "aws:name2": {"accessKeyId": "literal", "secretAccessKey": "two"}})
        with self.assertRaises(ValueError):
            kms.substitute({"aws:name1": {"accessKeyId": {"$$placeholder": True}}}, {first: "bad"})

    def test_master_key_fields_and_pinned_omission(self):
        for name in ("aws", "azure", "gcp", "kmip"):
            with self.assertRaises(ValueError):
                kms.master(name, None)
        for name in ("aws", "azure", "gcp"):
            with self.assertRaises(ValueError):
                kms.master(name, {}, c_driver=True)
            original = audit.MASTER[name]
            self.assertEqual(kms.master(name + ":name1", original), dict(original, provider=name + ":name1"))
        self.assertEqual(kms.master("kmip", None, c_driver=True), {"provider": "kmip"})
        self.assertEqual(kms.master("kmip", {}), {"provider": "kmip"})
        self.assertEqual(audit.create("kmip", delegated=True)["operations"][0]["arguments"]["opts"],
                         {"masterKey": {"delegated": True}})
        with self.assertRaises(ValueError):
            kms.master("kmip", {"delegated": 1})
        with self.assertRaises(ValueError):
            kms.master("local", kms.BAD_LOCAL)

    def test_configured_local_error_takes_no_cloud_parameters(self):
        plan = kms.invalid_local(sources.rows("vault_keys"))
        config, = [s.request["providers"] for s in plan.steps if "providers" in s.request]
        self.assertEqual(set(config), {"local"})
        invalid, = [s for s in plan.steps if s.request["api"].endswith("create_datakey")]
        self.assertEqual(invalid.request["provider"], "local")
        self.assertEqual(invalid.expect.fields["events"], [])
        self.assertIn("id", invalid.expect.absent)
        self.assertEqual(plan.steps[-2].expect.fields["reply"].fields["cursor"].fields["firstBatch"], [])
