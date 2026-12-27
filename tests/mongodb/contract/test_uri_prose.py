from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import uri_prose as model
from mongo80.terms import Violation, check


class UriProse(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = model.histories()

    def test_registered_inputs_only(self):
        self.assertEqual(contract.local_cases()[model.SUITE], self.plans)
        self.assertEqual((len(self.plans), sum(len(p.steps) for p in self.plans)), (14, 32))
        client, parser, bad_port = self.plans[:3]
        self.assertEqual([s.request["api"] for s in client.steps],
                         ["mongoc_client_new", "mongoc_client_get_uri", "mongoc_uri_get_string",
                          "mongoc_client_destroy"])
        self.assertEqual([s.request["uri"] for s in bad_port.steps], [model.BAD_PORT] * 3)
        with patch.object(driver, "_invoke_direct") as invoke:
            for p in (client, parser):
                first, *tail = p.steps
                driver.invoke_uri_prose("binary", p)
                invoke.assert_called_with("binary", p, "--uri-prose", "URI sentinel observer")
                changed = replace(first, request={**first.request, "uri": "mongodb://other/"})
                with self.assertRaises(ValueError):
                    driver.invoke_uri_prose("binary", replace(p, steps=(changed, *tail)))
                with self.assertRaises(ValueError):
                    driver.invoke_parser("binary", p)
            self.assertEqual(invoke.call_count, 2)

    def test_no_raw_return_or_unparsed_handles(self):
        client, parser, bad_port = self.plans[:3]
        for p in (client, parser):
            raw = p.steps[-2]
            self.assertEqual(raw.request["matchesOriginal"], model.URI)
            fields = raw.expect.fields
            self.assertIs(fields["original"], True)
            self.assertNotIn("value", fields)
            with self.assertRaises(Violation):
                check(raw.expect, {**fields, "value": model.URI}, {})
            with self.assertRaises(Violation):
                check(raw.expect, {**fields, "original": False}, {})
        for s in bad_port.steps:
            self.assertIs(s.expect.fields["success"], False)
        for p in self.plans:
            for s in p.steps:
                for token in (model.USER, model.PASSWORD):
                    self.assertNotIn(token.lower(), str(s.expect).lower())

    def test_whole_message_required(self):
        for p in self.plans[2:]:
            step = p.steps[0]
            fields = step.expect.fields
            check(step.expect, fields, {})
            if "message" in fields:
                changed = {"message": fields["message"] + model.PASSWORD}
            else:
                warning, = fields["diagnostics"]
                changed = {"diagnostics": [{**warning, "text": warning["text"] + model.USER}]}
            with self.assertRaises(Violation):
                check(step.expect, {**fields, **changed}, {})
        self.assertEqual(self.plans[7].steps[0].expect, self.plans[8].steps[0].expect)
        self.assertNotEqual(self.plans[7].steps[0].expect, self.plans[9].steps[0].expect)
