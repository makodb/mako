"""Comparisons, equality, ranges and original spelling from the pinned factory tests."""

import unittest

from mongo80 import collation, linguistic as lang, linguistic_cases as cases, stable_client
from mongo80.terms import Unsupported, same_pattern


def rank(**fields):
    return lang.comparison({"locale": "en_US", **fields}, set())


class LinguisticTests(unittest.TestCase):
    def test_accents_case_and_case_level_are_independent(self):
        for strength in (1, 2, 3):
            for first in ("upper", "lower", "off"):
                for level in (False, True):
                    with self.subTest(strength=strength, first=first, level=level):
                        opts = dict(strength=strength, caseFirst=first, caseLevel=level)
                        if not level and strength < 3 and first != "off":
                            with self.assertRaises(Unsupported):
                                rank(**opts)
                            continue
                        key = rank(**opts)
                        self.assertEqual(key("a") == key("á"), strength == 1)
                        if strength != 1:
                            self.assertLess(key("A"), key("á"))
                        if not level and strength < 3:
                            self.assertEqual(key("a"), key("A"))
                        elif first == "upper":
                            self.assertLess(key("A"), key("a"))
                        else:
                            self.assertLess(key("a"), key("A"))

    def test_tertiary_strength_preserves_a_canonical_tie(self):
        key = rank(strength=3, normalization=True)
        self.assertEqual(key("á"), key("a\u0301"))
        self.assertLess(key("a\u0301"), key("A\u0301"))
        self.assertLess(key("A"), key("á"))
        plan = next(h for h in cases.histories(driver=False) if h.name.endswith("composed"))
        for i, expected in ((1, [3, 6, 1, 5, 2, 4]), (3, [2, 4, 1, 5, 6, 3]),
                            (5, [1, 5]), (10, [3, 6])):
            batch = plan.steps[i].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in batch], expected)
        self.assertEqual([r["label"] for r in plan.steps[5].expect.fields["cursor"].fields["firstBatch"]],
                         ["a\u0301", "á"])

    def test_secondary_direction_and_german_locale_change_comparison(self):
        for flag in (False, True):
            key = rank(strength=2, backwards=flag)
            self.assertEqual(key("aá") < key("áa"), not flag)
            self.assertLess(key("aa"), key("áa"))
        for mode, expected in ((lang.DICTIONARY, ["of", "öf"]), (lang.PHONEBOOK, ["öf", "of"])):
            self.assertEqual(sorted(["of", "öf"], key=lang.comparison(mode, set())), expected)

    def test_spaces_hyphens_and_strengths(self):
        for opts in lang.VARIABLE:
            key = lang.comparison(opts, set())
            shifted = opts["alternate"] == "shifted" and opts["strength"] < 4
            self.assertEqual(key("a b") < key("ab"), not shifted)
            hyphen = shifted and opts["maxVariable"] == "punct"
            self.assertEqual(key("a-b") < key("ab"), not hyphen)
            self.assertEqual(key("a-b") == key("ab"), hyphen)

    def test_domain_rejects_unreviewed_modes_and_words(self):
        for mode in (dict(lang.NORMAL[0], normalization=1), dict(lang.CASE[0], strength=True),
                     dict(lang.DICTIONARY, strength=2), {"locale": "en_US", "caseFirst": "upper"},
                     dict(lang.BACKWARDS[0], backwards=0), dict(lang.VARIABLE[0], alternate="shift")):
            with self.assertRaises(Unsupported):
                collation.validate(mode)
        for mode, word in ((lang.DICTIONARY, "öffnen"), (lang.NORMAL[0], "a\u0300"),
                           (lang.VARIABLE[0], "a+b"), (lang.CASE[0], "a\u0301"),
                           (lang.BACKWARDS[0], ["aa"])):
            with self.assertRaises(Unsupported):
                lang.comparison(mode, set())(word)
        for predicate in ({"x.y": "of"}, {"x": {"$lte": "of"}}, {"x": 1}):
            with self.assertRaises(Unsupported):
                lang.matcher(predicate, lang.DICTIONARY, set())

    def test_collection_commands_preserve_modes_rows_and_counts(self):
        clients = stable_client.ordinary(cases.histories(driver=True))
        seen = set()
        for raw, client in zip(cases.histories(driver=False), clients, strict=True):
            for request, call in zip(raw.steps[1:-1], client.steps[1:-1], strict=True):
                self.assertIn("client.locale_reads", call.rules)
                event, = call.expect.fields["events"]
                mode = request.request["collation"]
                seen.add(tuple(mode.items()))
                self.assertTrue(same_pattern(mode, event["command"].fields["collation"]))
                self.assertTrue(same_pattern(mode, call.request["opts"]["collation"]))
                fields = request.expect.fields
                if "cursor" in fields:
                    self.assertEqual(fields["cursor"].fields["firstBatch"], call.expect.fields["rows"])
                else:
                    self.assertEqual(fields["n"].value, call.expect.fields["count"])
        self.assertEqual(seen, {tuple(mode.items()) for group in lang.PROFILES.values() for mode in group})
