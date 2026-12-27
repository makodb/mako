import unittest

import contract
import bsoncodec
from mongo80 import pattern_cases as cases, patterns
from mongo80.expressions import ExpressionFailure, value
from mongo80.predicate import predicate
from mongo80.terms import Long, Number, Regex, Unsupported, Violation, check


def search(text, pattern, **options):
    return {op: value({op: {"input": text, "regex": pattern, **options}}, {}, set()) for op in patterns.OPS}


class PatternTests(unittest.TestCase):
    def test_binary_grammar_and_separate_terminators(self):
        doc = {"r": Regex("^x", "im")}
        frame = b"\x0e\0\0\0\x0br\0^x\0im\0\0"
        self.assertEqual(bsoncodec.encode(doc), frame)
        self.assertEqual(bsoncodec.decode(frame), doc)
        for invalid in (b"imq", b"mi\0", b"ii\0"):
            with self.assertRaises(Violation):
                bsoncodec.decode(frame[:-4] + invalid + b"\0")
        with self.assertRaises(Unsupported):
            Regex("a\0b")
        with self.assertRaises(Violation):
            check(doc, {"r": "^x"}, {})
        with self.assertRaises(Violation):
            check(doc, {"r": Regex("^x", "i")}, {})

    def test_open_order_and_null_captures_in_utf8(self):
        found = search("é🚀Col Carol Cararol", Regex("(C(ar)*)ol"))
        matches = [{"match": "Col", "idx": 2, "captures": ["C", None]},
                   {"match": "Carol", "idx": 6, "captures": ["Car", "ar"]},
                   {"match": "Cararol", "idx": 12, "captures": ["Carar", "ar"]}]
        check(found["$regexFindAll"], matches, {})
        check(found["$regexFind"], matches[0], {})
        self.assertIs(found["$regexMatch"], True)
        for wrong in (6, 2.0, True, None):
            with self.assertRaises(Violation):
                check(found["$regexFind"], {**matches[0], "idx": wrong}, {})
        check(found["$regexFind"], {**matches[0], "idx": Long(2)}, {})
        for bad in (["C"], [None, "C"], ["C", ""]):
            with self.assertRaises(Violation):
                check(found["$regexFind"], {**matches[0], "captures": bad}, {})

    def test_search_is_leftmost_nonoverlapping_and_preserves_matched_text(self):
        self.assertEqual(search("LINELINK", "lin(e|k)", options="i")["$regexFindAll"], [
            {"match": "LINE", "idx": Number(0, True), "captures": ["E"]},
            {"match": "LINK", "idx": Number(4, True), "captures": ["K"]}])
        self.assertEqual(len(search("aaaaa", "aa")["$regexFindAll"]), 2)
        self.assertEqual(search("café", "cafe"),
                         {"$regexMatch": False, "$regexFindAll": [], "$regexFind": None})

    def test_every_flag_has_a_negative_control(self):
        for flag, text, pattern in (("i", "NAME", "name"), ("m", "a\nname\nb", "^name$"),
                                    ("s", "X\nY", "X.Y"), ("x", "name", "n a # ignore\nm e")):
            if flag != "x":
                self.assertFalse(search(text, pattern)["$regexMatch"])
            self.assertTrue(search(text, pattern, options=flag)["$regexMatch"])
        self.assertFalse(search("name", "n a m e")["$regexMatch"])
        self.assertTrue(search("name", "n a m e", options="x")["$regexMatch"])
        for op in patterns.OPS:
            with self.assertRaisesRegex(ExpressionFailure, "regex.conflict"):
                value({op: {"input": "x", "regex": Regex("x", "i"), "options": "m"}}, {}, set())

    def test_unsupported_grammar_stops_before_the_endpoint(self):
        for pattern in ("", "[ab]", "a+", "a?", "a*", "(a)*", "(a*)*", "(()", "a)", "a|b",
                        "(x)*(b)*z", r"\d", "a" * 97):
            with self.subTest(pattern=pattern), self.assertRaises(Unsupported):
                search("a", pattern)
        with self.assertRaises(Unsupported):
            search("café", "CAFE", options="i")
        with self.assertRaises(Unsupported):
            search("x", Regex("x", "s"))
        with self.assertRaises(Unsupported):
            search("x" * 257, "x")

    def test_bson_pattern_can_use_exactly_one_flag_source(self):
        for flags in ("i", "m", "im"):
            subject = "Blue\nblue"
            self.assertEqual(search(subject, Regex("^blue", flags)),
                             search(subject, Regex("^blue"), options=flags))
            with self.assertRaises(Unsupported):
                search(subject, Regex("^blue", flags), options="")

    def test_predicates_and_bson_membership(self):
        for selector, expected in zip(cases.selectors(), ([1, 2, 3, 4], [1, 2], [5], [2, 3, 4], [1, 2, 3, 4])):
            match = predicate({"s": selector}, set())
            self.assertEqual([d["_id"] for d in cases.lines() if match(d)], expected)
            self.assertFalse(match({"s": 1}))
        with self.assertRaises(Unsupported):
            predicate({"s": {"$in": [{"$regex": "name"}]}}, set())

    def test_word_replacement_changes_first_word_only(self):
        expr = cases.substitute()[-1]["$project"]["word"]
        pattern = expr["$replaceOne"]["find"]
        self.assertEqual(patterns.replace_word("blueberry blue blue", pattern, "navy", set()), "blueberry navy blue")
        self.assertEqual(patterns.replace_word("Blue  blue", pattern, "navy", set()), "Blue  navy")
        with self.assertRaisesRegex(ExpressionFailure, "text.string_find"):
            value(expr, {"s": "blueberry blue blue"}, set())
        with self.assertRaisesRegex(ExpressionFailure, "text.replace_all_pattern"):
            value({"$replaceAll": expr["$replaceOne"]}, {"s": "blue"}, set())
        dynamic = {"$cond": ["$choose", Regex(r"\bblue\b"), Regex(r"\bgreen\b")]}
        expr = cases.substitute(pattern=dynamic)[-1]["$project"]["word"]
        for choose in (True, False):
            with self.assertRaises(ExpressionFailure) as caught:
                value(expr, {"s": "green blue", "choose": choose}, set())
            self.assertEqual(caught.exception.code, 51745)
        step = next(h for h in cases.histories() if h.name == "aggregate-regex_replace_field").steps[1]
        reply = {"ok": 1, "cursor": {"ns": "contract.agg_regex_replace_field", "id": Long(0), "firstBatch": [
            {"_id": 1, "word": "green navy"}, {"_id": 2, "word": "navy blue"}]}}
        check(step.review.expect, reply, {})
        with self.assertRaises(Violation):
            check(step.expect, reply, {})
