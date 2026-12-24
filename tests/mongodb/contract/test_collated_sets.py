"""Distinct representatives must come from the matching documents."""

from itertools import permutations, product
import unittest

from mongo80 import collated_sets as sets, collation, query
from mongo80.terms import Bag, OneOf, Unsupported, Violation, check


def values(form):
    return [s for s in sets.plan(form).steps if s.command == "distinct"]


def expect(rows, mode):
    rules = set()
    actual = query.distinct([{"word": word} for word in rows], "word", mode, rules)
    return Bag(actual), rules


class CollatedSets(unittest.TestCase):
    def test_disjoint_classes_without_invented_spellings(self):
        terms = ["cafe", "CAFÉ", "tea", "Tea", "TEA", "cafe"]
        pattern, rules = expect(terms, sets.FRENCH)
        self.assertIn("collation.distinct", rules)
        self.assertEqual(pattern.members, [OneOf(("cafe", "CAFÉ")), OneOf(("tea", "Tea", "TEA"))])
        for pair in product(("cafe", "CAFÉ"), ("tea", "Tea", "TEA")):
            for arrangement in permutations(pair):
                check(pattern, list(arrangement), {})
        for wrong in ([], ["cafe"], ["café", "tea"], ["cafe", "teA"], ["cafe", "CAFÉ"],
                      ["cafe", "tea", "Tea"], ["cafe", "cafe"], ["tea", "tea"]):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})

    def test_secondary_accent_distinctions_and_case_level(self):
        rows = ["e", "E", "é", "É", "É"]
        groups = {(1, False): [["e", "E", "é", "É"]], (1, True): [["e", "é"], ["E", "É"]],
                  (2, False): [["e", "E"], ["é", "É"]], (2, True): [[s] for s in rows[:4]],
                  (3, False): [[s] for s in rows[:4]]}
        for (strength, case), classes in groups.items():
            pattern, rules = expect(rows, {"locale": "fr", "strength": strength, "caseLevel": case})
            self.assertEqual("collation.case" in rules, case)
            for choice in product(*classes):
                check(pattern, list(reversed(choice)), {})
            with self.assertRaises(Violation):
                check(pattern, ["e"] * (1 + len(classes)), {})

    def test_missing_null_arrays_and_mixed_keys(self):
        calls = values("elements")
        self.assertEqual(len(calls), 14)
        for step in (calls[0], calls[7]):
            self.assertTrue({"read.distinct_missing", "read.distinct_array", "collation.inherit",
                             "collation.distinct"} <= set(step.rules))
            pattern = step.expect.fields["values"]
            check(pattern, ["café", 3, "TEA", None], {})
            for wrong in (["café", 3, "TEA"], ["café", "3", "TEA", None],
                          ["café", 3, "TEA", None, None], ["café", 3, "TEA", None, []]):
                with self.assertRaises(Violation):
                    check(pattern, wrong, {})
        for step in (calls[6], calls[-1]):
            check(step.expect.fields["values"], ["cafe", "café", "CAFÉ", 3, "TEA", "tea", None], {})

    def test_filter_and_group_use_the_same_collation(self):
        calls = values("filtered")
        for i in (0, 21):
            word, ids = calls[i + 1:i + 3]
            check(word.expect.fields["values"], ["CAFÉ", "tea"], {})
            with self.assertRaises(Violation):
                # The collection contains CAFE and Tea but neither survived the filter.
                check(word.expect.fields["values"], ["CAFE", "Tea"], {})
            check(ids.expect.fields["values"], [0, 1, 3, 4, 6], {})
            check(calls[i + 19].expect.fields["values"], ["café", "cafe"], {})
            check(calls[i + 20].expect.fields["values"], [1, 4], {})

    def test_release_words_with_and_without_the_index(self):
        self.assertEqual(values("explicit")[0].expect.fields["values"], Bag([]))
        calls = values("inherited")
        for base in (0, 12):
            for i in (0, 3):
                words, filtered, ids = calls[base + i:base + i + 3]
                for word in ("foo", "FOO"):
                    check(words.expect.fields["values"], [word], {})
                    check(filtered.expect.fields["values"], [word], {})
                check(ids.expect.fields["values"], [2, 1], {})
            for i in (6, 9):
                words, filtered, ids = calls[base + i:base + i + 3]
                check(words.expect.fields["values"], ["foo", "FOO"], {})
                check(filtered.expect.fields["values"], ["foo"], {})
                check(ids.expect.fields["values"], [1], {})

    def test_distinct_read_options_and_command_match(self):
        for form in sets.FORMS:
            calls = [s for s in sets.client(form).steps if s.command == "distinct"]
            for raw, call in zip(values(form), calls, strict=True):
                self.assertEqual(call.request["api"], "mongoc_collection_read_command_with_opts")
                self.assertEqual(call.expect.fields["reply"], raw.expect)
                opts, body = call.request["opts"], call.request["command"]
                self.assertNotIn("collation", body)
                self.assertEqual(opts.get("collation"), raw.request.get("collation"))
                event, = call.expect.fields["events"]
                check(event["command"], {**body, **opts}, {})
                with self.assertRaises(Violation):
                    check(event["command"], body if opts else {**body, "collation": sets.BINARY}, {})

    def test_no_guess_for_unsupported_strings_or_numeric_rules(self):
        for value, mode in (("café", sets.ENGLISH), ("e\u0301", sets.FRENCH),
                            ("2", {"locale": "en_US", "numericOrdering": True})):
            with self.assertRaises(Unsupported):
                expect([value], mode)
        with self.assertRaises(Unsupported):
            collation.validate({**sets.ENGLISH, "numericOrdering": True})
        with self.assertRaises(Unsupported):
            collation.sort_key("100", sets.ENGLISH)
