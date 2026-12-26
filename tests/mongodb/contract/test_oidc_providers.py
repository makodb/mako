"""File priority, isolated HTTP objects and independent provider diagnostics."""

from copy import deepcopy
from urllib.parse import urlencode
from urllib.request import Request
import unittest

from mongo80 import oidc_providers as model
import oidc_provider_client as client
import oidc_providers_target as target


class Providers(unittest.TestCase):
    def test_request_headers_resource_and_optional_principal(self):
        for case in ("azure", "azure_user", "gcp"):
            req = model.history(case).steps[0].request
            if case == "gcp":
                fields, headers = {"audience": model.RESOURCE}, {"Metadata-Flavor": "Google"}
            else:
                fields = {"api-version": "2018-02-01", "resource": model.RESOURCE}
                headers = {"Accept": "application/json", "Metadata": "true"}
                if case == "azure_user":
                    fields.update(client_id=model.USERNAME)
            def sample(query, values, timeout=5):
                request = Request("https://fixture.invalid/?" + urlencode(query), headers=values)
                return client.request_sample(req, request, timeout)
            self.assertEqual(sample(fields, headers), {"method": "GET", "headers": True,
                                                       "bounded": True, "query": True})
            self.assertFalse(sample(fields, {})["headers"])
            self.assertFalse(sample({**fields, "client_id": "other"}, headers)["query"])
            for timeout in (0, None, True, 61):
                self.assertFalse(sample(fields, headers, timeout)["bounded"])

    def test_failed_response_reports_body_independently(self):
        for key in ("azure", "gcp"):
            for mode in ("_exception", "_error"):
                plan = model.history(key + mode)
                observed = [(plan.name, 1, None)]
                sample = {"wire": [], "labels": [], "result": "error", "reportedBody": False,
                          "requests": [{"method": "GET", "query": True, "bounded": True, "headers": True}]}
                records = [{"history": plan.name, "sample": sample}]
                verdict = [{"history": plan.name, "matched": False}]
                target.summarize(records, [plan], observed, verdict)
                with self.assertRaises(ValueError):
                    target.summarize(records, [plan], observed, [])
                sample["reportedBody"] = True
                with self.assertRaises(ValueError):
                    target.summarize(records, [plan], observed, verdict)
                verdict[0]["matched"] = True
                target.summarize(records, [plan], observed, verdict)
                sample["wire"].append("find")
                with self.assertRaises(ValueError):
                    target.summarize(records, [plan], observed, verdict)

    def test_unregistered_options_are_rejected_before_start(self):
        req = deepcopy(model.history("test").steps[0].request)
        req["properties"]["path"] = "/other"
        with self.assertRaises(ValueError):
            target.observe(27018, req)

    def test_only_the_priority_file_matches(self):
        self.check_file("both", "azure", "aws")

    def test_single_file_controls_use_their_own_label(self):
        self.check_file("aks", "azure", "aws")
        self.check_file("eks", "aws", "azure")

    def check_file(self, case, label, other):
        plan = model.history(case)
        self.assertEqual(plan.steps[0].request["properties"], {"ENVIRONMENT": "k8s"})
        sample = {"result": "ok", "wire": ["saslStart", "find"], "labels": [label],
                  "requests": [], "reportedBody": False}
        records = [{"history": plan.name, "sample": sample}]
        observed = [(plan.name, 1, None)]
        target.summarize(records, [plan], observed, [])
        for bad in ([other], [], ["unknown"]):
            sample["labels"] = bad
            with self.assertRaises(ValueError):
                target.summarize(records, [plan], observed, [])
