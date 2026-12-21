import unittest

import bsoncodec
import contract
from mongo80 import expressions, predicate, scripting as js, scripting_cases as cases
from mongo80.terms import Code, Long, Unsupported, Violation, check


class ScriptingTests(unittest.TestCase):
    def test_code_bytes_and_scope_length(self):
        for value, tag in (("a", 2), (Code("a"), 13), (Code("a", {}), 15)):
            self.assertEqual(bsoncodec.element(value)[0], tag)
        self.assertEqual(bsoncodec.element(Code("é"))[1], b"\x03\0\0\0\xc3\xa9\0")
        self.assertEqual(bsoncodec.element(Code("a", {}))[1], b"\x0f\0\0\0\x02\0\0\0a\0\x05\0\0\0\0")
        doc = {"v": Code("x", {"a": Long(1)})}
        data = bsoncodec.encode(doc)
        check(doc, bsoncodec.decode(data), {})
        for delta in (-1, 1):
            with self.assertRaises(Violation):
                bsoncodec.decode(data[:7] + bytes([data[7] + delta]) + data[8:])
        for bad in (None, "x", Code("x"), Code("x", {"a": 1}), Code("y", {"a": Long(1)})):
            with self.assertRaises(Violation):
                check(doc, {"v": bad}, {})
        for bad in ("a\0b", 5, False):
            with self.assertRaises(Unsupported):
                Code(bad)

    def test_where_checks_scope_and_rows(self):
        for body in (js.EXPRESSION, Code(js.PREDICATE), js.ALIAS):
            match = predicate.predicate({"$where": body, "team": "a"}, set())
            self.assertEqual([r["_id"] for r in cases.rows() if match(r)], [3])
        for body in ("unknown", 2, Code(js.PREDICATE, {})):
            with self.assertRaises(Unsupported):
                predicate.predicate({"$where": body}, set())
        with self.assertRaises(Unsupported):
            predicate.predicate({"list": {"$elemMatch": {"v": 1, "$where": js.PREDICATE}}}, set())

    def test_projection_is_closed_and_does_not_evaluate_source(self):
        value = expressions.value(cases.expr(), {"v": -2}, set())
        check(value, -6.0, {})
        check(value, -6, {})
        for wrong in (-2, True, 6, "-6"):
            with self.assertRaises(Violation):
                check(value, wrong, {})
        for expr in (cases.expr(body="unknown"), cases.expr(lang="JS"), cases.expr(args={}),
                     cases.expr(args=()), cases.expr(args=(True, 2)), cases.expr(body=Code(js.SCALE, {}))):
            with self.assertRaises(Unsupported):
                expressions.value(expr, {"v": 3}, set())

    def test_rejections_preserve_input_and_declaration(self):
        for plan in cases.histories():
            for i, step in enumerate(plan.steps):
                if any(key in step.rules for key in ("script.where_type", "script.nested",
                                                     "script.function_shape", "script.validator")):
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1}, {})
                    self.assertEqual(plan.steps[i+1].command, "create" if step.command == "create" else "find")

    def test_cursor_monitor_observes_code_and_followup_batches(self):
        plans = {p.name: p for p in contract.compile_plans("scripting")}
        call = plans["driver-script_predicate"].steps[-1]
        event, more = call.expect.fields["events"]
        check(event["command"].fields["filter"], {"$where": Code(js.PREDICATE)}, {})
        self.assertEqual(more["name"], "getMore")
        output = plans["driver-script_projection"].steps[-1].expect.fields
        self.assertEqual([e["name"] for e in output["events"]], ["aggregate", "getMore", "getMore"])
        check(output["rows"][0], {"_id": 1, "triple": -6, "negative": 4, "constant": 7}, {})
