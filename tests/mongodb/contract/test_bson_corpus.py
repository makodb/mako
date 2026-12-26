from collections import Counter
from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import command_evidence
import contract
import corpus_cases
import driver
from mongo80 import bson_corpus as model
from mongo80.terms import Binary, Code, Millis, Unsupported, Violation, check
import sources


class BsonCorpus(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("bson_corpus")
        cls.plans = contract.local_cases()[model.SUITE]

    def test_all_source_positions_including_release_exclusions(self):
        self.assertEqual(len({r["source"] for r in self.rows}), 34)
        self.assertEqual(len({(r["source"], r["line"]) for r in self.rows}), 995)
        self.assertEqual(Counter(r["releaseSkip"] for r in self.rows),
                         {None: 986, "CDRIVER-4017": 4, "CDRIVER-1879": 2, "CDRIVER-3500": 2, "CDRIVER-2223": 1})
        self.assertEqual(len(self.plans), len({p.name for p in self.plans}))
        self.assertEqual(len(self.plans), 2154)
        self.assertEqual(Counter(n for r in self.rows for n, _ in model.directions(r)),
                         {"canonical-render": 737, "canonical-parse": 737, "degenerate-render": 5,
                          "degenerate-parse": 325, "decimal": 131, "decode": 76, "parse": 51, "canonical-relax": 32,
                          "relaxed-parse": 32, "converted-render": 11, "converted-parse": 11})
        self.assertTrue(all(len(p.steps) == 1 and p.profile == "driver-local" for p in self.plans))
        self.assertEqual({p.steps[0].request["api"] for p in self.plans},
                         {row["name"] for row in sources.rows("bson_corpus_api")})

    def test_release_directions_use_the_same_inputs(self):
        by_name = {p.name: p.steps[0] for p in self.plans}
        pairs = [k for k in by_name if k.endswith("_261")]
        self.assertEqual(len(pairs), 5)
        for name in pairs:
            base, other = by_name[name.removesuffix("_261")], by_name[name]
            self.assertEqual(base.request, other.request)
            with self.assertRaises(Violation):
                check(base.expect.fields["value"], other.expect.fields["value"], {})

    def test_release_scope_and_legacy_date_retain_exact_bson(self):
        steps = {p.name.removeprefix("bson-corpus-"): p.steps[0] for p in self.plans}
        for name, value in (("code-valid-5-canonical-parse_261", Code("ab")),
                            ("code_w_scope-valid-4-canonical-parse_261", Code("é", {})),
                            ("top-parseErrors-31-date-value", Millis(42))):
            expected = steps[name].expect.fields["value"]["bson"]
            self.assertEqual(expected.data, bsoncodec.encode({"a": value}))
            with self.assertRaises(Violation):
                check(expected, Binary(bsoncodec.encode({"a": 42})), {})
        for n, sign in ((4, ""), (5, "-")):
            value = steps[f"double-valid-{n}-canonical-render_261"].expect.fields["value"]["json"]
            check(value, model.json_value('{"d":{"$numberDouble":"' + sign + '1234567892123200000.0"}}'), {})
            with self.assertRaises(Violation):
                check(value, model.json_value('{"d":' + sign + '1234567892123200000.0}'), {})

    def test_json_normalization_has_a_narrow_domain(self):
        norm = model.json_value
        self.assertEqual(norm(r'{"b":"\u00e9", "a": 2}'), norm('{"a":2,"b":"é"}'))
        for left, right in (("1.0", "1"), ("-0.0", "0.0"), ("true", "1"), ("[1,2]", "[2,1]"),
                            ('{"$numberDouble":"1.0"}', '{"$numberDouble":"1.00"}')):
            with self.assertRaises(Violation):
                check(norm(left), norm(right), {})
        for text in ('{"a":0,"a":1}', "NaN", "Infinity", "1e999"):
            with self.assertRaises(Unsupported):
                norm(text)
        with self.assertRaises(ValueError):
            corpus_cases.check({"group": "parseErrors", "type": "0x00", "string": "{"})

    def test_only_lossy_inputs_relax_reverse_byte_identity(self):
        valid = [r for r in self.rows if r["group"] == "valid"]
        self.assertEqual(sum(bool(r.get("lossy")) for r in valid), 12)
        for r in valid:
            for name, step in model.directions(r):
                if name not in ("canonical-parse", "degenerate-parse"):
                    continue
                expected = step.expect.fields["value"]
                self.assertTrue(expected["accepted"])
                if r.get("lossy"):
                    self.assertNotIn("bson", expected)
                else:
                    self.assertEqual(expected["bson"], Binary(bytes.fromhex(r["canonical_bson"])))

    def test_shared_renderer_gets_credit_only_in_its_own_suite(self):
        local = contract.local_cases()
        sites = command_evidence.Sites({}, ("bson-corpus", "bson-prose"))
        sites.local("bson-corpus", self.plans, [])
        sites.local("bson-prose", local["bson-prose"], [p.name for p in local["bson-prose"]])
        result = sites.functions()
        self.assertEqual(result["libbsonProse"]["passed"], len(sources.rows("bson_prose_api")))
        self.assertEqual(result["libbsonCorpus"]["passed"], 0)
        self.assertIn("bson_as_relaxed_extended_json", result["libbsonCorpus"]["uncredited"])

    def test_changed_fixture_is_rejected_before_invocation(self):
        plan = self.plans[0]
        step, = plan.steps
        fake = replace(step, request=dict(step.request, bson=Binary(b"")))
        with patch("driver._invoke_direct") as invoke:
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_bson_corpus(None, replace(plan, steps=(fake,)))
            invoke.assert_not_called()
