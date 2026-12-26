"""The tests parse literal inputs only. No connection is opened."""

from dataclasses import replace
import unittest

import private_profiles
from mongo80 import uri_literals as model
from mongo80.terms import Long, Violation, check


class LiteralTests(unittest.TestCase):
    def test_boolean_spelling_and_deprecation_are_independent(self):
        cases = list(model.values())
        self.assertEqual(len(cases), 29)
        expected = {"true": True, "1": True, "yes": True, "y": True, "t": True,
                    "false": False, "0": False, "-1": False, "no": False, "n": False, "f": False}
        seen = set()
        for text, value in expected.items():
            for original in (text, model.encoded(text)):
                p, = (p for p in cases if p.steps[0].request["uri"].endswith("?retryReads=" + original))
                seen.add(p.name)
                first, option, _ = p.steps
                notice = text not in ("true", "false")
                self.assertEqual(first.expect.fields["warned"], notice)
                self.assertEqual(len(first.expect.fields["diagnostics"]), int(notice))
                predicate = option.expect.fields["value"]
                check(predicate, {"retryreads": value}, {})
                with self.assertRaises(Violation):
                    check(predicate, {"retryreads": int(value)}, {})
        self.assertEqual(len(seen), 22)

    def test_empty_input_is_not_zero_or_false(self):
        for p in model.values():
            if "_empty_" not in p.name:
                continue
            first, option, _ = p.steps
            key = first.request["uri"].split("?")[1].split("=")[0].lower()
            check(option.expect.fields["value"], {}, {})
            for value in (0, False, None, Long(0)):
                with self.assertRaises(Violation):
                    check(option.expect.fields["value"], {key: value}, {})

    def test_separator_predictions_keep_the_same_constructor_input(self):
        first, other = [p for p in model.userinfo() if "second_at" in p.name]
        before = ("uri-settings", None, first, ())
        after = ("uri-settings", None, other, ())
        self.assertIn("same URI", private_profiles.local_relation(before, after))
        step = other.steps[1]
        forged = replace(step, request={"api": "mongoc_uri_get_tls"})
        bad = replace(other, steps=(other.steps[0], forged, other.steps[-1]))
        with self.assertRaises(ValueError):
            private_profiles.local_relation(before, (*after[:2], bad, ()))

    def test_property_and_path_escapes(self):
        raw, escaped = model.properties()
        self.assertEqual(raw.steps[1:], escaped.steps[1:])
        self.assertNotEqual(raw.steps[0].request, escaped.steps[0].request)
        self.assertEqual(model.encoded("猫"), "%E7%8C%AB")
        paths = {p.steps[0].request["uri"].split("/")[-1] for p in model.databases() if len(p.steps) == 1}
        self.assertEqual(paths, {"a%2Fb", "a%5Cb", "a%20b", "a%22b", "a%24b"})
