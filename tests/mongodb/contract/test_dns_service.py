"""Pure grammar checks and the parser-only service schedules."""

from dataclasses import replace
import unittest

import private_profiles
from mongo80 import dns_service as spec, dns_srv


class ServiceTests(unittest.TestCase):
    def test_length_and_vocabulary(self):
        self.assertEqual([spec.allowed(s) for s in spec.VALUES], [True] * 7 + [False] * 8)
        for i in range(1, 65):
            self.assertEqual(spec.allowed("a" * i), i <= 62)
        for c in map(chr, range(128)):
            self.assertEqual(spec.allowed("a" + c + "b"), c.isalnum() or c == "-")
        self.assertFalse(spec.allowed("é"))

    def test_target_grammar_is_separate_from_the_service_label(self):
        for suffix in (None, ".example.test"):
            for c in map(chr, range(128)):
                if c == ".":
                    continue
                observed = dns_srv.decision("db.example.test", "a" + c + "b.example.test", suffix)
                self.assertEqual(observed, "VALID" if c.isalnum() or c in "_-" else "INVALID_NAME")
            self.assertEqual(dns_srv.decision("db.example.test", "a..example.test", suffix), "INVALID_NAME")
            self.assertEqual(dns_srv.decision("db.example.test", "Node_1.EXAMPLE.TEST.", suffix), "VALID")

    def test_public_and_c_error_predictions_share_input(self):
        plans = {p.name: p for p in spec.histories()}
        self.assertEqual(len(plans), 26)
        for p in plans.values():
            if not p.name.endswith("_261"):
                continue
            public = plans[p.name[:-4]]
            def program(plan):
                return dns_srv.SUITE, None, plan, ()
            self.assertEqual(private_profiles.local_relation(program(public), program(p)), "same local inputs and calls")
            self.assertTrue(public.steps[0].expect.fields["warned"])
            self.assertTrue(p.steps[0].expect.fields["invalidArgument"])
            changed = replace(p, steps=(replace(p.steps[0], request={"api": "mongoc_uri_new"}),))
            with self.assertRaises(ValueError):
                private_profiles.local_relation(program(public), program(changed))

    def test_standard_scheme_exclusions(self):
        plans = [p for p in spec.histories() if "standard" in p.name]
        self.assertEqual(len(plans), 3)
        for p in plans:
            step, = p.steps
            self.assertTrue(step.request["uri"].startswith("mongodb://"))
            self.assertTrue(step.expect.fields["invalidArgument"])
