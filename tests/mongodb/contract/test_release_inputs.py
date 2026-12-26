from dataclasses import replace
import unittest

import contract
import offline_checks
from mongo80 import idl_inputs as inputs
from mongo80.terms import Binary, Bind, Contains, Kind, Long, OneOf, Ref, Step, TimeFloor, fail, ok
import release_inputs
import sources


class InputTypes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {row["symbol"]: row for row in sources.rows("declarations") if "command" not in row}

    def form(self, expr, value, scope=None, **options):
        return inputs.domain({"type": expr, **options}, value, self.types, scope or {})

    def test_width_enums_variants_and_array_members(self):
        F = inputs.Form
        for expr, good, bad in [
            ("bool", False, 0), ("int", 1, True), ("int", 1, Long(1)), ("int", 0, 2**31),
            ("long", Long(5), 5), ("safeBool", 1, "yes"), ("safeInt64", 1.0, False),
            ("uuid", Binary(bytes(16), 4), Binary(bytes(16))), ("uuid", Binary(bytes(16), 4), Binary(b"a", 4)),
            ("bindata_generic", Binary(b"x"), Binary(b"x", 4)),
            ("ValidationLevel", "off", False), ("QueryType", "range", "Range"),
            ({"array": {"variant": ["int", "string"]}}, ["a", 2], ["a", True]),
            ({"variant": [{"array": "int"}, {"array": "string"}]}, [1, 2], [1, "a"]),
        ]:
            with self.subTest(expr=expr):
                self.assertIs(self.form(expr, good), F.CHECKED)
                self.assertIs(self.form(expr, bad), F.OUTSIDE)
        self.assertIs(self.form("safeDouble", 1, validator={"gt": "0", "lte": "1"}), F.CHECKED)
        for v in (0, -1, 1.00001, float("nan"), float("inf")):
            self.assertIs(self.form("safeDouble", v, validator={"gt": "0", "lte": "1"}), F.OUTSIDE)
        self.assertIs(self.form("IDLAnyType", 25, ignore=True), F.IGNORED)
        self.assertIs(self.form("IDLAnyType", 25), F.CHECKED)
        self.assertIs(self.form("string", "value", validator={"callback": "check"}), F.CUSTOM)
        self.assertIs(self.form("string", 1, validator={"callback": "check"}), F.OUTSIDE)

    def test_decimal_bounds_do_not_round_through_a_double(self):
        from mongo80.decimal128 import parse
        valid = {"gte": "0", "lte": "2147483648"}
        for text in ("-0", "2147483648", "2147483647", "0.00"):
            self.assertIs(self.form("safeInt64", parse(text), validator=valid), inputs.Form.CHECKED)
        for text in ("-1", "NaN", "Infinity", "-Infinity", "2147483648.00000000000001", "-1E-6176"):
            self.assertIs(self.form("safeInt64", parse(text), validator=valid), inputs.Form.OUTSIDE)

    def test_symbolic_types_come_from_earlier_calls(self):
        F = inputs.Form
        refs = [Ref("cursor")]
        self.assertIs(self.form({"array": "cursorId"}, refs), F.UNRESOLVED)
        self.assertIs(self.form({"array": "cursorId"}, refs, {"cursor": Kind.LIVE_CURSOR}), F.CHECKED)
        self.assertIs(self.form("timestamp", Ref("time"), {"time": TimeFloor(Ref("base"))}), F.CHECKED)
        self.assertIs(self.form("object", Ref("p"), {"p": OneOf(({}, Contains({})))}), F.CHECKED)
        self.assertIs(self.form("object", Ref("p"), {"p": OneOf(({}, False))}), F.UNRESOLVED)
        self.assertIs(self.form("uuid", Ref("id"), {"id": Kind.BINARY}), F.OUTSIDE)
        self.assertIs(self.form("uuid", Ref("id", Kind.UUID4)), F.CHECKED)
        self.assertIs(self.form("uuid", Ref("id"), {"id": Kind.UUID}), F.CHECKED)
        step = Step((), {"getMore": Ref("cursor")}, ok(cursor=Bind("cursor", Kind.LIVE_CURSOR)))
        audit = release_inputs.RequestAudit(self.types, contract.handles)
        site = {"history": "cursor", "step": 1}
        after = audit.bind({}, step, site)
        with self.assertRaisesRegex(ValueError, "unresolved"):
            audit.check("getMore", [{"type": "cursorId"}], [(step, site)])
        self.assertEqual(after, {"cursor": Kind.LIVE_CURSOR})
        with self.assertRaisesRegex(ValueError, "duplicate"):
            audit.bind(after, step, site)

    def test_all_nested_values_count_and_invalid_success_fails(self):
        fields = [{"type": "string"}]
        step = Step((), {"insert": "coll", "a": [{"x": "a"}, {"other": 2}, {"x": 3}]}, fail(14))
        audit = release_inputs.RequestAudit(self.types, contract.handles)
        site = {"history": "items", "step": 1}
        audit.bind({}, step, site)
        data = audit.check("a[].x", fields, [(step, site)])
        self.assertEqual(data["values"], {"checked": 1, "outside": 1})
        self.assertEqual(data["rejectionSites"][0]["occurrence"], 1)
        with self.assertRaisesRegex(ValueError, "unreviewed success"):
            audit.check("a[].x", fields, [(replace(step, expect=ok()), site)])

    def test_all_declared_paths_and_only_documented_alternatives(self):
        data = offline_checks.planned("declarations")
        counts = data["bsonInputs"]
        self.assertEqual(counts["paths"], 688 + 60)
        self.assertEqual(counts.get("custom", 0), 0)
        self.assertEqual(counts.get("unresolved", 0), 0)
        self.assertGreater(counts["ignored"], 0)
        self.assertEqual(counts["outside"], counts["rejected"] + 2)
        self.assertEqual(counts["pathsWithRejection"], 739)
        self.assertEqual({k: v for k, v in counts.items() if k.startswith("boundary.")},
                         {"boundary.rejection": 739, "boundary.competing": 1,
                          "boundary.ignored": 2, "boundary.allTypes": 6})
        examples = {item["path"]: item["domain"] for item in data["genericInputs"]}
        self.assertEqual(examples["$db"]["boundary"], "ignored")
        self.assertEqual(examples["$audit"]["boundary"], "competing")
        for path in ("comment", "$replData"):
            self.assertEqual(examples[path]["boundary"], "allTypes")
            self.assertEqual(len(examples[path]["bsonTypeExamples"]), 21)
        self.assertEqual(counts["alternate"], 2)
        option, = [item for item in data["genericInputs"] if item["path"] == "$queryOptions"]
        site, = option["domain"]["otherDeclaration"]
        self.assertEqual((site["rule"], site["alternate"]),
                         ("declaration.find_omission", "declaration.find_legacy_strict"))
        step = next(s for p in contract.compile_plans("wire") for s in p.steps
                    if s.review and s.review.rule == "declaration.find_legacy_strict")
        for altered in (replace(step, review=None), replace(step, on_member=True)):
            with self.assertRaisesRegex(ValueError, "unreviewed success"):
                release_inputs.alternate(altered, site, "$queryOptions", None)
        audit, = [item for item in data["genericInputs"] if item["path"] == "$audit"]
        site, = audit["domain"]["otherDeclaration"]
        self.assertEqual((site["rule"], site["alternate"]), ("shared.scalar", "shared.strict_audit"))
        step = next(s for p in contract.compile_plans("wire") for s in p.steps if "shared.scalar" in s.rules)
        with self.assertRaisesRegex(ValueError, "unreviewed success"):
            release_inputs.alternate(replace(step, review=None), site, "$audit", 1)
        with self.assertRaisesRegex(ValueError, "unreviewed success"):
            release_inputs.alternate(step, site, "$audit", True)
