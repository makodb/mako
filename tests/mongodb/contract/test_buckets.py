import unittest
from dataclasses import replace

from mongo80 import bucket_cases as cases
from mongo80.aggregation import pipeline
from mongo80.buckets import InvalidBucket, PREFERRED, partition
from mongo80.decimal128 import parse
from mongo80.terms import Bag, Long, Unsupported, Violation, check


class BucketTests(unittest.TestCase):
    def test_half_open_edges_and_no_empty_buckets(self):
        rows = [{"v": key} for key in (-1, 0, 5, 6, 15)]
        result = pipeline(rows, [cases.fixed([0, 5, 10, 15], default=15)], set())
        expected = [{"_id": 0, "count": 1}, {"_id": 5, "count": 2}, {"_id": 15, "count": 2}]
        check(result, expected, {})
        for wrong in (expected[:-1], expected + [{"_id": 10, "count": 0}],
                      [*expected[:2], {"_id": 15, "count": 1}]):
            with self.assertRaises(Violation):
                check(result, wrong, {})

    def test_input_order_and_explicit_outputs(self):
        result = pipeline(cases.samples(), cases.folded(), set())
        self.assertIsInstance(result, Bag)
        entries = {row["_id"]: row for row in result.members}
        self.assertEqual(entries[20], {"_id": 20, "members": [4, 7], "total": 19})
        self.assertNotIn("count", entries[10])
        with self.assertRaises(Unsupported):
            pipeline(cases.samples(), cases.folded()[1:], set())

    def test_invalid_configuration_is_distinct_from_an_unsupported_model_choice(self):
        for spec, reason in ((cases.fixed([1]), "boundaries"), (cases.fixed([1, 1]), "boundaries"),
                             (cases.fixed([0, 2], default=0), "default_range"),
                             (cases.fixed([0, 20]), "unmatched"), (cases.auto(0), "positive")):
            with self.assertRaisesRegex(InvalidBucket, reason):
                pipeline(cases.samples(), [spec], set())
        for spec in (cases.auto(2, granularity="unknown"), cases.auto(Long(2**31))):
            with self.assertRaises(Unsupported):
                pipeline(cases.samples(), [spec], set())

    def test_only_the_registered_array_comparison_has_an_independent_tail(self):
        from mongo80 import stable_client
        import run

        wire = cases.array_comparison(driver=False)
        client = next(stable_client.ordinary([cases.array_comparison(driver=True)]))
        for plan in (wire, client):
            self.assertEqual([i for i in range(1, 4) if run.independent_tail(plan, i)], [2])
            changed = replace(plan, steps=(*plan.steps[:-1], plan.steps[0]))
            self.assertFalse(run.independent_tail(changed, 2))

    def test_automatic_maximum_is_inclusive_only_at_the_end(self):
        rows = [{"v": k} for k in (2, 5, 10, 0)]
        result = pipeline(rows, [cases.auto(2)], set())
        a = {"_id": {"min": 0, "max": 5}, "count": 2}
        b = {"_id": {"min": 5, "max": 10}, "count": 2}
        check(result, [b, a], {})
        for wrong in ([a, a], [a, {**b, "count": 1}], [a, {**b, "_id": {"min": 5, "max": 11}}]):
            with self.assertRaises(Violation):
                check(result, wrong, {})
        tied = pipeline(cases.records(1, 2, 2, 3), [cases.auto(2)], set())
        check(tied, [{"_id": {"min": 1, "max": 3}, "count": 3},
                     {"_id": {"min": 3, "max": 3}, "count": 1}], {})
        with self.assertRaises(Violation):
            check(tied, [{"_id": {"min": 1, "max": 2}, "count": 2},
                         {"_id": {"min": 2, "max": 3}, "count": 2}], {})

    def test_width_is_fixed_and_last_partition_absorbs_the_remainder(self):
        for n, size, counts in ((3, 8, [3, 3, 2]), (3, 7, [2, 2, 3]), (5, 7, [1, 1, 1, 1, 3]),
                                (2, 5, [3, 2]), (5, 8, [2, 2, 2, 2]), (8, 3, [1, 1, 1])):
            rows = cases.records(*reversed(range(size)))
            result = pipeline(rows, [cases.auto(n)], set())
            self.assertEqual([r["count"] for r in result.members], counts)
        for keys, sizes in (((2, 0, 2, 2, 1, 2, 2), [2, 5]), ((2, 0, 2, 2, 1, 2, 2, 2), [8]),
                            ((0, 0, 0, 0, 1, 2, 3, 4), [4, 3, 1])):
            parts = partition([(v, i) for i, v in enumerate(keys)], 3, set())
            self.assertEqual([len(rows) for _, rows in parts], sizes)

    def test_canonical_values_ambiguous_representations_and_minimum_elements(self):
        mixed = pipeline(cases.records("a", 1, "b", 2, 0.0), [cases.auto(2)], set())
        check(mixed, [{"_id": {"min": 0.0, "max": "a"}, "count": 3},
                      {"_id": {"min": "a", "max": "b"}, "count": 2}], {})
        for pair in ((1, Long(1)), (parse("1.1"), parse("1.10")), ([1], [1.0])):
            with self.assertRaises(Unsupported):
                pipeline(cases.records(*pair), [cases.auto(1)], set())
        with self.assertRaises(Unsupported):
            partition([([5, 0], 1), ([1, 0], 2)], 2, set(), array_sort=True)
        wire = cases.array_comparison(driver=False).steps[1]
        cursor = cases.array_comparison(driver=True).steps[1]
        lexical = wire.expect.fields["cursor"].fields["firstBatch"]
        elements = wire.review.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(lexical, cursor.expect.fields["rows"])
        self.assertEqual(elements, cursor.review.expect.fields["rows"])
        self.assertEqual([r["_id"]["min"] for r in lexical.members], [[1, 6], [5, 2], [8, 9]])
        self.assertEqual([r["_id"]["min"] for r in elements.members], [[7, 0], [5, 2], [8, 9]])
        with self.assertRaises(Violation):
            check(lexical, elements.members, {})

    def test_original_order_survives_key_sort_and_reversal(self):
        original = cases.records(3, 0, 2, 1)
        for r in original:
            r["info"] = {"i": r["_id"]}
        for d, ids in ((1, [[1, 3], [0, 2]]), (-1, [[3, 1], [2, 0]])):
            result = pipeline(original, cases.incoming(2, d), set())
            for row, expected in zip(result.members, ids, strict=True):
                for k in ("members", "front", "back"):
                    self.assertEqual(row[k], expected)
                self.assertEqual((row["first"], row["last"]), tuple(expected))
                self.assertEqual(row["winner"], {"i": expected[-1]})
        with self.assertRaises(Unsupported):
            pipeline(original, cases.incoming(2)[1:], set())

    def test_artwork_prices_keep_the_decimal_quantum_and_push_skips_absent_only(self):
        rows = cases.artwork()
        prices = pipeline(rows, [cases.auto(4, "$price")], set())
        endpoints = list(map(parse, ("76.04", "159.00", "199.99", "385.00", "483.00")))
        expected = [{"_id": {"min": a, "max": b}, "count": 2} for a, b in zip(endpoints, endpoints[1:])]
        check(prices, expected, {})
        expected[0]["_id"]["max"] = parse("159")
        with self.assertRaises(Violation):
            check(prices, expected, {})
        output = {"years": {"$push": "$year"}, "count": {"$sum": 1}}
        stages = [{"$sort": {"_id": 1}}, cases.auto(3, "$year", output=output)]
        result = pipeline(rows, stages, set())
        self.assertEqual(result.members[0], {"_id": {"min": None, "max": 1913}, "count": 3, "years": [1902]})
        self.assertEqual(result.members[1]["years"], [1925, 1913, 1918])
        rows[3]["year"] = None
        self.assertEqual(pipeline(rows, stages, set()).members[0]["years"], [1902, None])

    def test_preferred_edges_cover_every_row_once(self):
        rows = [{"_id": k} for k in reversed(range(100))]
        counts = {"R20": [20, 20, 23, 27, 10], "E24": [20, 23, 25, 23, 9],
                  "POWERSOF2": [32, 32, 36], "1-2-5": [20, 30, 50]}
        self.assertEqual(set(PREFERRED), set(counts))
        for name, expected in counts.items():
            rules = set()
            result = pipeline(rows, [cases.auto(5, "$_id", granularity=name)], rules)
            self.assertIn("bucket.preferred", rules)
            self.assertEqual([bucket["count"] for bucket in result.members], expected)
            self.assertEqual(sum(expected), len(rows))

    def test_bad_requests_have_an_error_step_and_a_final_data_check(self):
        plan = next(h for h in cases.histories() if h.name == "aggregate-bad_buckets")
        self.assertEqual(plan.steps[-1].command, "find")
        for step in plan.steps[1:-1]:
            check(step.expect, {"ok": 0, "code": 2, "errmsg": "invalid"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "cursor": {"firstBatch": []}}, {})
