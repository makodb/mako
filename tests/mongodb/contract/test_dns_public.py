from collections import Counter
from dataclasses import replace
from unittest.mock import patch
import unittest

import contract
import driver
from mongo80 import dns_public as model
from mongo80.terms import Unsupported, Violation, check
import sources


class PublicDeploymentTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("dns_public")
        cls.zone = {r["owner"]: r["answers"] for r in sources.rows("dns_zone")}
        cls.plans = model.histories(cls.rows, cls.zone)

    def test_public_deployment_coverage(self):
        self.assertEqual(len(self.rows), 66)
        self.assertEqual(self.plans, contract.local_cases()[model.SUITE])
        self.assertEqual(Counter(p.group for p in self.plans), {"replica-set": 54, "sharded": 4, "load-balanced": 9})
        self.assertEqual(sum(p.ping for p in self.plans), 30)
        self.assertEqual(sum(p.eventual is None for p in self.plans), 29)
        self.assertEqual(sum(len(p.steps) for p in self.plans), 143)
        self.assertEqual(sum("hosts" in p.eventual.fields for p in self.plans if p.eventual), 32)
        self.assertTrue(all("@" not in p.steps[0].request["uri"] for p in self.plans if p.ping))

    def test_public_inputs_preserve_spelling_and_map_to_same_data(self):
        commas = [p for p in self.plans if "dbname_with_commas" in p.name]
        self.assertEqual(len(commas), 2)
        self.assertNotEqual(commas[0].steps[0].request["uri"], commas[1].steps[0].request["uri"])
        for p in commas:
            self.assertEqual(p.steps[1].request["parsed"], {"defaultDatabase": "some,db"})
        upper, = [p for p in self.plans if "uppercase_hostname" in p.name]
        self.assertEqual(upper.steps[0].request["host"], "TEST1.TEST.BUILD.10GEN.CC")
        self.assertEqual(len(upper.steps[0].request["records"]), 2)

    def test_deployment_assertions_are_frozen_and_distinct(self):
        p, = [p for p in self.plans if "sharded_srvmaxhosts_less_than" in p.name]
        step = {"pinged": True, "hosts": ["localhost.test.build.10gen.cc:27017"]}
        check(p.eventual, step, {})
        for bad in ({"pinged": False}, {"hosts": []}, {"hosts": ["localhost:27017"]}):
            with self.assertRaises(Violation):
                check(p.eventual, {**step, **bad}, {})
        with patch.object(driver, "_invoke_direct") as invoke:
            with self.assertRaises(ValueError):
                driver.invoke_dns("binary", replace(p, ping=False))
            invoke.assert_not_called()
        with self.assertRaises(Unsupported):
            model.deployed({"uri": "mongodb+srv://name@cluster.test/"}, {})
