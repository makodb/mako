from collections import Counter
from dataclasses import replace
from unittest.mock import patch
import unittest

import contract
import driver
from mongo80 import dns_srv as model
from mongo80.terms import Unsupported, Violation, check
import sources


class SrvTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("srv_hosts")
        cls.plans = model.histories(cls.rows)

    def test_release_tables_match_the_independent_label_rule(self):
        self.assertEqual(self.plans, contract.local_cases()[model.SUITE])
        self.assertEqual(Counter(r["assertion"] for r in self.rows),
                         {"VALID": 23, "INVALID": 17, "INVALID_NAME": 4, "INVALID_LEVELS": 4, "INVALID_SUFFIX": 7})
        self.assertEqual(len({r["first"] for r in self.rows}), 14)
        self.assertEqual(sum("srvAnswer" in s.request for p in self.plans for s in p.steps), 81)
        with self.assertRaises(Unsupported):
            model.histories([{**self.rows[0], "assertion": "BAD"}, *self.rows[1:]])

    def test_normalization_and_alignment(self):
        self.assertEqual(model.labels("München.example.net."), ("xn--mnchen-3ya", "example", "net"))
        for name in model.RESERVED:
            self.assertEqual(model.decision("host", "db." + name, name), "VALID")
            self.assertEqual(model.decision("host", name, name), "INVALID_SUFFIX")
        self.assertEqual(model.decision("mongo.local", "mongo.local"), "INVALID_LEVELS")
        self.assertEqual(model.decision("mongo.local", "my_hostmongo.local"), "INVALID")
        self.assertEqual(model.decision("a.host.local", "a.host.local"), "VALID")
        self.assertEqual(model.decision("x", "A.EXAMPLE.TEST.", ".Example.Test."), "VALID")
        self.assertEqual(model.decision("x", "cluster.my_domain.net", "my_domain.net"), "VALID")
        self.assertEqual(model.decision("host", "other.test", "my.test"), "INVALID_SUFFIX")
        self.assertEqual(model.decision("host", "node.xn--mnchen-3ya.example.net", "münchen.example.net"), "VALID")
        with self.assertRaises(Unsupported):
            model.decision("host", "x.com", "com")

    def test_copy_retains_validation_and_observer_is_closed(self):
        p, = [p for p in self.plans if p.name == "dns_srv_copy"]
        calls = [s for s in p.steps if "srvAnswer" in s.request]
        self.assertEqual(calls[:2], calls[2:])
        failed = calls[-1].expect.fields["validation"]
        message = 'must end with srvallowedhostssuffix ".mydomain.net"'
        check(failed, {"accepted": False, "nameResolution": True, "message": message}, {})
        with self.assertRaises(Violation):
            check(failed, {"accepted": False, "nameResolution": True, "message": "must be subdomain"}, {})
        with patch.object(driver, "_invoke_direct") as invoke:
            driver.invoke_dns_srv("program", p)
            invoke.assert_called_once_with("program", p, "--dns-srv", "SRV observer")
            changed = replace(calls[0], request={**calls[0].request, "srvAnswer": "another.example"})
            with self.assertRaises(ValueError):
                driver.invoke_dns_srv("program", replace(p, steps=(*p.steps[:2], changed, *p.steps[3:])))
