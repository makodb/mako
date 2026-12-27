from collections import Counter
import unittest

import bsoncodec
import private_profiles
import sources
from mongo80 import decimal128, decimal_inputs as model
from mongo80.terms import Decimal128, Unsupported, Violation, check


class DecimalInputs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = sources.rows("bson_corpus")
        cls.local = {plan.name: plan for plan in model.local(cls.data)}

    def test_declared_corpus_inputs_have_direct_api_coverage(self):
        inputs = list(model.sources(self.data))
        self.assertEqual(Counter(kind for _, kind, _ in inputs),
                         {"canonical": 606, "degenerate": 319, "invalid": 131})
        expected = Counter(text for _, _, text in inputs)
        plain = Counter()
        sized = Counter()
        rendered = []
        for plan in self.local.values():
            for step in plan.steps:
                req = step.request
                if step.rules[0] in (model.PARSE, model.REJECT):
                    if "size" in req:
                        sized[req["text"], req["size"]] += 1
                    else:
                        plain[req["text"]] += 1
                if step.rules[0] in (model.RENDER, model.NONCANONICAL):
                    rendered.append(req["number"].bits)
        self.assertEqual(expected, plain)
        self.assertEqual(Counter({(text, n): count for text, count in expected.items()
                                  for n in (-1, len(text))}), sized)
        self.assertCountEqual(rendered, [n.bits for _, _, n in model.documents(self.data)])
        self.assertEqual(len(rendered), 607)

    def test_parse_result_includes_bits_and_status(self):
        step = next(model.construct("-0.00", "canonical"))
        value = {"accepted": True, "number": decimal128.parse("-0.00")}
        check(step.expect.fields["value"], value, {})
        with self.assertRaises(Violation):
            check(step.expect.fields["value"], {**value, "number": decimal128.parse("-0")}, {})
        negative = next(model.construct("1E+6145", "invalid"))
        expected = negative.expect.fields["value"]
        check(expected, {"accepted": False, "number": Decimal128(decimal128.NAN)}, {})
        with self.assertRaises(Violation):
            check(expected, {"accepted": False, "number": Decimal128(decimal128.NAN | 1)}, {})
        with self.assertRaises(Unsupported):
            list(model.construct("2E3", "invalid"))

    def test_local_competing_predictions_have_identical_bson_input(self):
        releases = [p for k, p in self.local.items() if k.endswith("_261")]
        self.assertEqual(len(releases), 8)
        for release in releases:
            main = self.local[release.name.removesuffix("_261")]
            a, b = [("bson-prose", None, p, ()) for p in (main, release)]
            self.assertEqual(private_profiles.local_relation(a, b), "same local inputs and calls")
            self.assertEqual(bsoncodec.encode(main.steps[0].request), bsoncodec.encode(release.steps[0].request))

    def test_constructor_errors_do_not_predict_aggregation_errors(self):
        raw, clients = model.histories(self.data)
        self.assertEqual((len(raw), len(clients)), (164, 164))
        seen, inexact, contrasted = [], [], []
        for first, second in zip(raw, clients, strict=True):
            insert, read, expr = first.steps
            self.assertEqual((read.command, expr.command), ("find", "aggregate"))
            docs = insert.request["documents"]
            self.assertEqual(second.steps[0].request["documents"], docs)
            rows = expr.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(rows, second.steps[2].expect.fields["rows"])
            invalid = "_invalid_" in first.name
            if invalid:
                self.assertEqual(docs[0]["v"], "1.00")
            for doc, row in zip(docs[int(invalid):], rows[int(invalid):], strict=True):
                seen.append(doc["v"])
                if invalid and row["value"] != "invalid":
                    inexact.append(doc["v"])
            if expr.review:
                contrasted.append(first.name)
                self.assertEqual(expr.review.rule, "convert.truncate_decimal")
                self.assertEqual(second.steps[-1].review.rule, "client.truncate_decimal")
        self.assertCountEqual(seen, [text for _, _, text in model.sources(self.data)])
        self.assertEqual((len(inexact), len(contrasted)), (9, 4))
