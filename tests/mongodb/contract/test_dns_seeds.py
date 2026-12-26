from collections import Counter
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch
import unittest

import contract
import driver
from mongo80 import dns_seeds as model
from mongo80.terms import Unsupported, Violation, check
import published_dns
import sources


class DnsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("dns_examples")
        cls.zone = {r["owner"]: r["answers"] for r in sources.rows("dns_zone")}
        cls.plans = model.histories(cls.rows, cls.zone)

    def test_zone_and_fixture_scope(self):
        self.assertEqual(Counter(a["kind"] for v in self.zone.values() for a in v),
                         {"A": 2, "SRV": 27, "TXT": 10})
        self.assertEqual(Counter(r["group"] for r in self.rows), {"load-balanced": 9, "replica-set": 49, "sharded": 6})
        self.assertEqual([r["name"] for r in self.rows if r["skip"]], ["txt-record-with-overridden-uri-option"])
        self.assertEqual(self.plans, contract.local_cases()[model.SUITE])
        self.assertEqual(Counter(len(p.steps) for p in self.plans), {1: 31, 3: 34})
        with self.assertRaises(ValueError):
            published_dns.zone("```dns\nx. 86400 IN A example.org\n```")
        with self.assertRaises(ValueError):
            published_dns.zone("```dns\nx. 86400 IN TXT unquoted\n```")

    def test_custom_service_keeps_both_source_inputs(self):
        variants = [p.steps[0] for p in self.plans if "srv_service_name_" in p.name]
        self.assertEqual([len(s.request["records"]) for s in variants], [1, 2])
        for step in variants:
            self.assertEqual(step.expect.fields["lookups"][0], "_customname._tcp.test22.test.build.10gen.cc")
        with self.assertRaises(Unsupported):
            model.histories(self.rows, {**self.zone, "_customname._tcp.test22.test.build.10gen.cc": []})
        with self.assertRaises(Unsupported):
            model.choose({"seeds": ["db:27017"]}, [])

    def test_select_a_subset_and_join_txt_fragments(self):
        step = next(p.steps[0] for p in self.plans if "one_txt_record_multiple_strings" in p.name)
        self.assertEqual(step.request["text"], ["replicaSet=repl0"])
        sample = next(p.steps[0] for p in self.plans if "less_than_srv_records" in p.name)
        subset = sample.expect.fields["seeds"]
        for port in ("27017", "27018"):
            check(subset, ["localhost.test.build.10gen.cc:" + port], {})
        for bad in ([], ["other:27017"], ["localhost.test.build.10gen.cc:27017"] * 2):
            with self.assertRaises(Violation):
                check(subset, bad, {})

    def test_query_order_has_a_separate_obligation(self):
        plans = model.order(self.rows, self.zone)
        self.assertEqual(plans, contract.local_cases()[model.ORDER])
        self.assertEqual(len(plans), 10)
        public = {p.name: p.steps[0] for p in plans if not p.name.endswith("_261")}
        self.assertEqual(len(public), 6)
        failure = {"events": [], "success": False, "lookups": []}
        for p in plans:
            if p.name.endswith("_261"):
                alternative = p.steps[0]
                primary = public[p.name.removesuffix("_261")]
                self.assertEqual(primary.request, alternative.request)
                self.assertEqual(alternative.rules, ("client.uri_dns_parse_261",))
                check(alternative.expect, failure, {})
                with self.assertRaises(Violation):
                    check(alternative.expect, {**failure, "lookups": primary.expect.fields["lookups"]}, {})
                continue
            if p.name.endswith("_both"):
                other = public[p.name.removesuffix("_both") + "_order"].request
                request = p.steps[0].request
                key = request["uri"].rsplit("&", 1)[-1]
                self.assertIn(key, other["text"][0].split("&"))
                self.assertEqual(request, {**other, "uri": other["uri"] + "&" + key})
            check(p.steps[0].expect, {**failure, "lookups": p.steps[0].expect.fields["lookups"]}, {})
            with self.assertRaises(Violation):
                check(p.steps[0].expect, failure, {})
        for p in self.plans:
            if p.name.endswith(("uri_with_port", "uri_with_two_hosts")):
                check(p.steps[0].expect, failure, {})
                with self.assertRaises(Violation):
                    check(p.steps[0].expect, {**failure, "lookups": ["query"]}, {})

    def test_frozen_dns_inputs_and_separate_observer(self):
        p = self.plans[0]
        with patch.object(driver, "_invoke_direct") as invoke:
            driver.invoke_dns(Path("private/driver"), p)
            invoke.assert_called_once_with(Path("private/driver-dns"), p, "--mock", "DNS observer")
            changed = replace(p.steps[0], request={**p.steps[0].request, "records": []})
            with self.assertRaises(ValueError):
                driver.invoke_dns("program", replace(p, steps=(changed, *p.steps[1:])))
