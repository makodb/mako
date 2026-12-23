from collections import Counter
from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import uri_parser, uri_release
from mongo80.terms import Long, Violation, check


class UriReleaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.all_rows = sources.rows("uri_cases")
        cls.programs = contract.local_cases()[uri_release.SUITE]

    def test_release_probes_do_not_replace_or_promote_public_cases(self):
        expected = [r for r in self.all_rows if r["exceptions"] or r["skip"]]
        public = contract.local_cases()[uri_parser.SUITE]
        self.assertEqual(len(public), 313)
        self.assertEqual(len(self.programs), 60)
        self.assertFalse(set(p.name for p in public).intersection(p.name for p in self.programs))
        for r, p in zip(expected, self.programs, strict=True):
            self.assertEqual((p.first, p.last, p.index), (r["first"], r["last"], r["index"]))
            self.assertEqual(p.steps[0].request["uri"], r["uri"])
            self.assertEqual(p.profile, "driver-local")
            self.assertTrue(all(s.command is None and s.expect.fields["events"] == [] for s in p.steps))
        counts = Counter(p.steps[0].rules[0].removeprefix("client.uri_release_") for p in self.programs)
        self.assertEqual(counts, {"ignored": 21, "oidc": 1, "warning": 2, "negative": 4,
                                  "eager": 23, "canonical": 5, "dotted": 4})

    def test_early_failure_requires_a_real_invalid_argument(self):
        for plan in self.programs:
            parse = plan.steps[0]
            if parse.expect.fields["success"]:
                continue
            self.assertEqual(len(plan.steps), 1)
            result = {"events": [], "success": False, "hasError": True, "invalidArgument": True,
                      "warned": parse.expect.fields.get("warned", False), "invalidDatabase": True}
            check(parse.expect, result, {})
            for key in ("invalidArgument", "hasError", "success"):
                with self.assertRaises(Violation):
                    check(parse.expect, {**result, key: not result[key]}, {})
            if "invalidDatabase" in parse.expect.fields:
                with self.assertRaises(Violation):
                    check(parse.expect, {**result, "invalidDatabase": False}, {})

    def test_negative_timeouts_and_absent_options_are_observed(self):
        for p in self.programs:
            if not p.steps[0].expect.fields["success"]:
                continue
            self.assertEqual(p.steps[-1].request, {"api": "mongoc_uri_destroy"})
            step = p.steps[2]
            if step.request["api"] == "mongoc_uri_get_option_as_int32":
                self.assertFalse(p.steps[0].expect.fields["warned"])
                self.assertIn(step.request["option"], uri_release.NEGATIVE)
                for wrong in (0, 27, Long(-2)):
                    with self.assertRaises(Violation):
                        check(step.expect.fields["value"], wrong, {})
            elif step.request["api"] == "mongoc_uri_get_options":
                self.assertTrue(p.steps[0].expect.fields["warned"])
                options = step.expect.fields["value"]
                self.assertTrue(options.absent)
                check(options, {}, {})
                for absent in options.absent:
                    with self.assertRaises(Violation):
                        check(options, {absent: False}, {})

    def test_changed_release_program_cannot_open_an_adapter(self):
        p = self.programs[0]
        call = p.steps[0]
        wrong = replace(call, request={**call.request, "uri": "mongodb://example.invalid"})
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_parser(None, replace(p, steps=(wrong, *p.steps[1:])))
