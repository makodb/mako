"""Declaration indexes must preserve order, duplicates and indirect mentions."""

from dataclasses import dataclass
import unittest
from unittest.mock import patch

import contract
import declaration_coverage as decl
from mongo80.terms import Bind, Contains, IfPresent, Kind, LastField, OneOf, OrderedDocument, Ref, Step, fail, ok


def fields(*names):
    return [(name, {"privatePath": False}) for name in names]


def site(name, response, **args):
    return Step((), {"find": "data", **args}, response), {"history": name}


class CoverageIndex(unittest.TestCase):
    def test_nested_array_hits_internal_and_repeated_occurrences(self):
        rows = [site("unrelated", ok(), a={"x": 1}), site("error", fail(2), items=[{"x": 1}]),
                site("empty", ok(), items=[]), site("internal", ok(), items=[{"x": 1}]),
                site("normal", ok(), items=[{"x": 1}, {"x": 2}])]
        rows[3][1]["internalHandshake"] = True
        rows.append(rows[-1])
        paths = fields("items[]", "items[].x", "items[].x", "items[].y", "none")
        index = decl.indexed_requests(dict(paths), rows)
        self.assertEqual(index["items"], rows[1:])
        self.assertEqual(index["none"], [])
        result = {item["path"]: item for item in decl.inputs(paths, rows, set())}
        self.assertEqual(result["items[]"]["occurrences"], 5)
        nested = result["items[].x"]
        self.assertEqual(nested["outcomes"], {"error": 1, "ok": 3})
        self.assertEqual(nested["example"], {"history": "normal"})
        self.assertEqual(len(nested["definitions"]), 2)
        self.assertEqual(result["items[].y"]["status"], "absent")

    def test_implicit_mentions_and_exclusions_agree_with_full_scan(self):
        rows = [site("omitted", Contains({"ok": True}, ("zero", "never", "zero"))),
                site("optional", ok(x=IfPresent({"y": 1}))),
                site("both", OneOf((ok(x={"y": 1}), ok(x={"y": 2})))),
                site("either", OneOf((ok(x={"y": 1}), ok()))),
                site("namespace", ok(**{"db.c": {"a": 1}})),
                site("unused", ok(irrelevant=True)), site("end", ok(zero=1))]
        paths = fields("x", "x.y", "zero", "never", "never.child", "unknown", "{namespace}.a")
        with patch.object(decl, "indexed_replies", return_value={}):
            expected = list(decl.replies(paths, rows))
        actual = list(decl.replies(paths, rows))
        self.assertEqual(actual, expected)
        by_name = {item["path"]: item for item in actual}
        self.assertEqual(by_name["zero"]["occurrences"], 2)
        self.assertEqual(by_name["x.y"]["observations"], {"required": 1, "conditional": 2})
        self.assertEqual(by_name["never.child"]["status"], "excluded")
        self.assertEqual(by_name["{namespace}.a"]["status"], "required")

    def test_exact_and_wrapped_replies_retain_each_possible_witness(self):
        payload = {"field": 1}
        patterns = [payload, LastField(payload, "field"), OrderedDocument(payload), IfPresent(payload),
                    Bind("bound", payload), Contains(payload), Contains({}, ("field",))]
        rows = [site(str(i), p) for i, p in enumerate(patterns)]
        index = decl.indexed_replies(["field", "field.other", "missing"], rows)
        self.assertEqual(index["field"], rows)
        self.assertEqual(index["missing"], rows[3:5])
        self.assertTrue(all(decl.mention(p, ("field",)) for p in patterns))

    def test_handle_walk_uses_current_values_in_declared_order(self):
        @dataclass
        class Pair:
            first: object
            last: object

        pair = Pair(None, [True, 1, 0.5, Kind.INTEGER])
        self.assertEqual(list(contract.handles(pair)), [])
        pair.first = Bind("a", Kind.INTEGER)
        pair.last.append({"use": Ref("a")})
        self.assertEqual(list(contract.handles(pair)), [pair.first, Ref("a")])
        pair.last[0] = IfPresent(pair.first)
        with self.assertRaisesRegex(ValueError, "optional terms"):
            list(contract.handles(pair))
