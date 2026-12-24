from dataclasses import replace
import unittest

from mongo80.terms import Contains, History, Long, Number, OneOf, Step, fail, ok
import option_evidence as options


def option(path="n", line=8, label="integer"):
    return {"role": "option", "path": path, "typeLabel": label, "line": line}


def operation(x, *, expect=None, **kw):
    return Step(("example",), {"find": "test", "n": x, "$db": "lab"}, ok() if expect is None else expect, **kw)


def sites(*steps, missed=()):
    return {"find": [(step, {"suite": "all", "profile": "standalone", "history": "check", "step": i,
                             "verified": i not in missed}) for i, step in enumerate(steps, 1)]}


def book(*cells):
    return {"find": {"fields": list(cells) or [option()]}}


class OptionEvidenceTests(unittest.TestCase):
    def test_nested_change_at_one_position_preserves_bson_order_and_width(self):
        command = {"find": "t", "specs": [{"n": 1}, {"n": 2, "hint": "idx"}]}
        def change(**options):
            return {**command, "specs": [{"n": 1}, options]}

        path = "specs[].n"
        self.assertTrue(options.only_change(command, change(n=3, hint="idx"), path))
        for altered in (command, change(n=2, hint="other"), change(hint="idx", n=3),
                        change(hint="idx"), change(n=3, hint="other"),
                        {**command, "specs": [{"n": 3}, {"n": 4, "hint": "idx"}]},
                        {**command, "specs": [{"n": 1}]}):
            self.assertFalse(options.only_change(command, altered, path))
        self.assertTrue(options.only_change({"indexHints": {"ns": 1}}, {"indexHints": {"ns": 2}},
                                            "indexHints[].ns"))
        self.assertFalse(options.only_change({"a": 1}, {"a": 2}, "<parameter>"))
        for a, b in ((1, Long(1)), (0.0, -0.0), (True, 1), ({"a": 1, "b": 2}, {"b": 2, "a": 1})):
            self.assertFalse(options.same(a, b))
            self.assertFalse(options.only_change({"n": 1, "m": a}, {"n": 2, "m": b}, "n"))

    def test_most_specific_supplied_option_receives_pair_credit(self):
        good = operation({"k": "valid"})
        bad = operation({"k": "invalid"}, expect=fail(2))
        manual = book(option("n", label="document"), option("n.k", 9, "string"))
        index = options.collect(manual, sites(good, bad))
        parent, child = index["options"]
        self.assertNotIn("valuePair", parent)
        self.assertEqual(parent["typedOnError"]["passed"], 1)
        self.assertEqual(child["valuePair"]["passed"], 1)
        self.assertEqual(index["totals"]["paired"], {"planned": 1, "passed": 1})

    def test_aggregate_and_control_verdict_are_both_required(self):
        good = operation(1)
        bad = operation("x", expect=fail(14), invalid_type="n")
        for missed in ((1,), (2,), (1, 2)):
            index = options.collect(book(), sites(good, bad, missed=missed))
            self.assertEqual(index["totals"]["typePair"], {"planned": 1, "passed": 0})
            example = index["options"][0]["typePair"]["example"]
            self.assertFalse(example["verified"])
            self.assertEqual((example["control"], example["step"]), (1, 2))
            self.assertEqual(index["options"][0]["typePair"]["uncredited"],
                             [{**example, "positions": list(missed)}])
        index = options.collect(book(), sites(good, bad, good, missed=(1,)))
        witness = index["options"][0]["typePair"]
        self.assertEqual((witness["planned"], witness["passed"]), (2, 1))
        self.assertEqual(witness["example"]["control"], 3)
        missed, = witness["uncredited"]
        self.assertEqual((missed["step"], missed["control"], missed["positions"]), (2, 1, [1]))
        self.assertFalse(missed["verified"])
        self.assertEqual(index["options"][0]["accepted"]["uncredited"][0]["positions"], [1])
        self.assertNotIn("uncredited", index["options"][0]["invalidType"])
        self.assertEqual(index["totals"]["invalidType"], {"planned": 1, "passed": 1})

    def test_later_valid_type_must_not_hide_an_accepted_invalid_value(self):
        bad = operation("x", expect=fail(14), invalid_type="n")
        good = operation(1)
        other = replace(bad, request={**bad.request, "n": False})
        data = options.collect(book(), sites(bad, good, other, missed=(1,)))
        row, = data["options"]
        self.assertEqual(data["totals"]["typePair"], {"planned": 1, "passed": 1})
        for key in ("invalidType", "typePair"):
            self.assertEqual(row[key]["passed"], 1)
            self.assertEqual(row[key]["example"]["step"], 3)
            self.assertEqual(row[key]["uncredited"][0]["positions"], [1])
        structural = options.planned(book(), [History("test", (bad, good, other))])
        self.assertNotIn("uncredited", structural["options"][0]["typePair"])

    def test_ill_typed_and_malformed_published_cells_are_rejected(self):
        bad = operation("x", expect=fail(14), invalid_type="n")
        for broken in (replace(bad, expect=ok()), replace(bad, invalid_type=None),
                       operation(2, expect=fail(14), invalid_type="n")):
            with self.assertRaises(ValueError):
                options.collect(book(), sites(broken))
        with self.assertRaises(ValueError):
            options.collect(book(option(), option(label="document")), sites(bad))
        entries = sites(bad)
        entries["find"][0][1]["verified"] = 1
        with self.assertRaises(ValueError):
            options.collect(book(), entries)

    def test_plan_only_preserves_both_manual_rows_without_inventing_a_result(self):
        plan = History("check", (operation(2), operation(3, expect=fail())))
        index = options.planned(book(option(), option(line=12)), [plan])
        self.assertEqual((index["cells"], index["distinct"]), (2, 1))
        self.assertEqual(index["totals"]["valuePair"], {"planned": 1})
        row, = index["options"]
        self.assertEqual(row["cells"], ["manual/reference/command/find.txt#L8", "manual/reference/command/find.txt#L12"])
        self.assertNotIn("passed", row["accepted"])
        self.assertNotIn("verified", row["valuePair"]["example"])

    def test_endpoint_or_history_changes_and_item_errors_cannot_supply_a_control(self):
        good = operation(1)
        bad = operation(-2, expect=fail(2))
        for changed in (replace(good, flags=2), replace(good, sequence="docs"), replace(good, on_member=True),
                        replace(good, reopen_before=True), replace(good, start_before=1),
                        replace(good, pending=ok()), replace(good, expect=OneOf((ok(), fail()))),
                        replace(good, expect=Contains({"ok": Number(1), "writeErrors": [{}]})),
                        replace(good, expect=Contains({"ok": Number(1), "writeConcernError": {}})),
                        replace(good, expect=ok(nErrors=1))):
            index = options.collect(book(), sites(changed, bad))
            self.assertEqual(index["totals"]["paired"]["planned"], 0)
        for key in ("suite", "history", "profile"):
            entries = sites(good, bad)
            entries["find"][0][1][key] = "other"
            index = options.collect(book(), entries)
            self.assertEqual(index["totals"]["paired"]["planned"], 0)
