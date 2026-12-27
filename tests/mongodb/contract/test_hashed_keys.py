import unittest

import contract
import sources
from mongo80 import expressions, hash_values, hashed_cases as keys, text_transform
from mongo80.terms import Long, Unsupported, Violation, check


class HashedKeyTests(unittest.TestCase):
    def test_each_seed_is_private_to_its_history(self):
        namespaces = [(step.request["$db"], step.request["insert"])
                      for plan in keys.histories() for step in plan.steps if "insert" in step.request]
        self.assertEqual(len(set(namespaces)), 4)
        self.assertEqual(len(set(namespaces)), len(namespaces))

    def test_release_keys_are_type_and_order_sensitive(self):
        for item, key in ((0, 4854801880128277513), (False, 6289544573401934092),
                          (42.123, -944302157085130861), (Long(42), -944302157085130861),
                          (float("nan"), 4854801880128277513), ([], 8849948234993459283),
                          ({"a": "abc", "b": Long(123)}, 4771603801758380216)):
            value = expressions.value({keys.OP: "$v"}, {"v": item}, set())
            check(value, Long(key), {})
            for wrong in (key, float(key), Long(key - 1)):
                with self.assertRaises(Violation):
                    check(value, wrong, {})
        with self.assertRaises(Unsupported):
            hash_values.key({"b": Long(123), "a": "abc"})
        raw = {h.name: h for h in keys.histories()}
        for call in keys.clients():
            if call.name.startswith("driver-index_vectors_"):
                plan = raw[call.name.removeprefix("driver-")]
                expected = plan.steps[1].expect.fields["cursor"].fields["firstBatch"]
                check(call.steps[1].expect.fields["rows"], expected, {})

    def test_exact_published_example_and_bson_width(self):
        example, _ = sources.rows("hashed_keys")
        self.assertEqual(example["input"], keys.TEXT)
        result = expressions.value({keys.OP: "$val"}, {"val": example["input"]}, set())
        check(result, Long(example["long"]), {})
        for wrong in (example["long"], float(example["long"]), Long(example["long"] + 1)):
            with self.assertRaises(Violation):
                check(result, wrong, {})
        with self.assertRaises(Unsupported):
            expressions.value({keys.OP: "other text"}, {}, set())
        self.assertFalse(text_transform.literal_projection({"v": {keys.OP: {"$eq": ["$x", "a"]}}}))

    def test_only_documented_integral_equivalence_is_required(self):
        _, example = sources.rows("hashed_keys")
        plan = next(h for h in keys.histories() if h.name == "index_key_numeric")
        insert, query = plan.steps
        self.assertEqual([s["v"] for s in insert.request["documents"]],
                         [*example["equivalent"], Long(example["whole"])])
        expected = query.expect.fields["cursor"].fields["firstBatch"]
        for opaque in (Long(-7), Long(257)):
            values = [{"_id": i, "key": opaque} for i in range(1, 5)]
            check(expected, values, {})
            for wrong in (int(opaque), Long(opaque - 1), 1.0):
                with self.assertRaises(Violation):
                    check(expected, [*values[:2], {"_id": 3, "key": wrong}, values[3]], {})

    def test_driver_preserves_collation_and_drains_the_cursor(self):
        raw, client = [p for p in contract.compile_plans("hashed-keys")
                       if p.name in ("index_key_text", "driver-hashed_index")]
        self.assertEqual(raw.steps[-1].expect, raw.steps[-2].expect)
        call = client.steps[-1]
        self.assertEqual(call.request["opts"]["collation"], raw.steps[-1].request["collation"])
        self.assertEqual([e["name"] for e in call.expect.fields["events"]], ["aggregate", "getMore"])
