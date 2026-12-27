from dataclasses import replace
import unittest

import driver
from mongo80 import kms, kms_configuration as fields, kms_inputs as m, kms_tls
from mongo80.terms import Unsupported, Violation, check


class KMSInputs(unittest.TestCase):
    def test_legacy_and_unified_empty_shapes_have_different_meanings(self):
        doc = {k: {} for k in m.CLOUD}
        self.assertEqual(m.resolve(doc, {}), (doc, {}))
        with self.assertRaises(Unsupported):
            m.resolve(doc, {}, legacy=True)
        supplied = m.inputs()
        full, tls = m.resolve({**doc, "kmip": {}, "local:name2": m.LOCAL}, supplied, legacy=True)
        for provider in (*m.CLOUD, "kmip"):
            self.assertEqual(full[provider], {k: supplied[provider, k] for k in fields.FIELDS[provider]})
        self.assertEqual(full["local:name2"], m.LOCAL)
        self.assertEqual(tls, {"kmip": m.TLS})
        self.assertTrue(all(not d for d in doc.values()))

    def test_only_the_requested_slots_are_populated(self):
        doc = {"aws": {"accessKeyId": kms.PLACEHOLDER}, "kmip:name1": {"endpoint": "literal"}}
        with self.assertRaises(Unsupported):
            m.resolve(doc, {})
        values = {("aws", "accessKeyId"): "selected", ("aws", "secretAccessKey"): "unused"}
        full, tls = m.resolve(doc, values)
        self.assertEqual(full, {**doc, "aws": {"accessKeyId": "selected"}})
        self.assertEqual(tls, {"kmip:name1": m.TLS})
        self.assertEqual(doc["aws"]["accessKeyId"], kms.PLACEHOLDER)
        with self.assertRaises(Unsupported):
            m.resolve({"aws": {"email": kms.PLACEHOLDER}}, m.inputs())
        with self.assertRaises(Unsupported):
            m.resolve({"azure": {"clientId": "explicit"}}, m.inputs(), legacy=True)

    def test_account_selection_and_temporary_inputs(self):
        aws = {"accessKeyId": kms.PLACEHOLDER}
        doc = {k: aws for k in ("aws", "aws:name1", "aws:name2")}
        full, _ = m.resolve(doc, m.inputs())
        self.assertEqual(full["aws"], full["aws:name1"])
        self.assertEqual(full["aws:name2"], {"accessKeyId": "second-accessKeyId"})
        self.assertNotEqual(full["aws:name2"], full["aws"])
        doc = {"aws": {**aws, "secretAccessKey": "literal", "sessionToken": kms.PLACEHOLDER}}
        temp, _ = m.resolve(doc, m.inputs())
        self.assertEqual(temp, {"aws": {"accessKeyId": "temporary-accessKeyId", "secretAccessKey": "literal",
                                       "sessionToken": "temporary-sessionToken"}})

    def test_only_constructor_state_is_claimed(self):
        plans = list(m.histories())
        self.assertEqual(len({p.name for p in plans}), 17)
        for p in plans:
            step, = p.steps
            self.assertIsNone(step.command)
            self.assertIn(step.request["api"], (kms_tls.AUTO, kms_tls.EXPLICIT))
            rule, = step.rules
            ok = rule not in (m.NAMED, m.MISSING)
            check(step.expect, {"success": ok, "events": []}, {})
            for bad in ({"success": not ok, "events": []}, {"success": ok, "events": ["find"]}):
                with self.assertRaises(Violation):
                    check(step.expect, bad, {})

    def test_adapter_rejects_changed_configuration_or_operation(self):
        plan = next(m.histories())
        self.assertIn("127.0.0.1:1/", driver.connection_string(1, plan, None))
        step, = plan.steps
        for change in ({"tls": {}}, {"providers": {}}, {"api": "mongoc_client_encryption_create_datakey"}):
            bad = replace(step, request={**step.request, **change})
            with self.assertRaises(ValueError):
                driver.connection_string(1, replace(plan, steps=(bad,)), None)
