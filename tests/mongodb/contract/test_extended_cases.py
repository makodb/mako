from dataclasses import replace
import json
import unittest
from unittest.mock import patch

import bsoncodec
import driver
import extended_cases
import sources
from mongo80 import extended_json as model
from mongo80.terms import Binary, Long, Violation, check


class ExtendedExamples(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.steps = {p.name.removeprefix("bson-ejson-"): p.steps[0] for p in model.histories()}

    def test_example_radices_are_different(self):
        source = sources.rows("extended_binary")
        self.assertEqual([(row["line"], row["spelling"], row["subtype"]) for row in source],
                         [(340, "80", 80), (391, "80", 128)])
        for name, subtype in (("decimal", 80), ("hexadecimal", 128)):
            step = self.steps["subtype-" + name]
            self.assertEqual(step.request["renderDocument"]["b"], Binary(b"123", subtype))
            value = {"value": json.dumps({"b": model.form(subtype)["BinaryUserDefined"]})}
            extended_cases.project(step.request, value)
            check(step.expect.fields["value"], value["value"], {})
            other = self.steps["subtype-" + ("decimal" if name == "hexadecimal" else "hexadecimal")]
            with self.assertRaises(Violation):
                check(other.expect.fields["value"], value["value"], {})

    def test_canonical_conversion_and_object_order(self):
        step = self.steps["canonical"]
        form = model.form(80)
        form["Double"]["$numberDouble"] = "42.420000000000002"
        value = {"value": json.dumps(form)}
        extended_cases.project(step.request, value)
        check(step.expect.fields["value"], value["value"], {})
        for wrong in ({**form, "Int64": {"$numberInt": "42"}}, {**form, "Double": {"$numberDouble": 42.42}},
                      dict(reversed(list(form.items())))):
            value = {"value": json.dumps(wrong)}
            extended_cases.project(step.request, value)
            with self.assertRaises(Violation):
                check(step.expect.fields["value"], value["value"], {})

    def test_integer_width_and_relaxed_example(self):
        self.assertEqual(len(self.steps), 46)
        for key, kind in (("int2147483647", int), ("int2147483648", Long),
                          ("int-2147483648", int), ("int-2147483649", Long), ("overflow9223372036854775808", float)):
            self.assertIs(type(self.steps[key].expect.fields["value"]["document"]["v"]), kind)
        doc = model.native(80)
        self.assertIs(type(doc["Int64"]), Long)
        for mode, sent, expected in (("printed", model.native(128), Long), ("relaxed-input", {**doc, "Int64": 42}, int)):
            step = self.steps[mode]
            result = {"value": {"accepted": True, "document": Binary(bsoncodec.encode(sent))}}
            extended_cases.project(step.request, result)
            self.assertIs(type(result["value"]["document"]["Int64"]), expected)
            check(step.expect.fields["value"], result["value"], {})

    def test_query_operator_and_invalid_wrapper(self):
        eq = self.steps["type-int"]
        self.assertEqual(eq.expect.fields["value"]["document"], {"zipCode": {"$type": 2}})
        self.assertEqual(self.steps["filter-options"].expect.fields["value"]["document"]["$options"], "ix")
        self.assertFalse(self.steps["oid-extra"].expect.fields["value"]["accepted"])
        self.assertTrue(self.steps["ref"].expect.fields["value"]["accepted"])

    def test_depth_counts_objects_including_root(self):
        for level in (100, 200):
            text = self.steps[f"parse-depth-{level}"].request["json"]
            self.assertEqual(model.nested(level).data, bsoncodec.encode(json.loads(text)))
            doc = {"value": text}
            extended_cases.project({"inspectDepth": True}, doc)
            self.assertEqual(doc["value"], level)
        wrong = {"value": '{"x":{"extra":{}}}'}
        extended_cases.project({"inspectDepth": True}, wrong)
        self.assertIsNone(wrong["value"])

    def test_reader_predictions_have_identical_inputs_and_distinct_diagnostics(self):
        programs = list(model.reader_release())
        errors = [p for p in programs if p.name.endswith("_261")]
        self.assertEqual((len(programs), len(errors)), (9, 5))
        for program in errors:
            name = program.name.removeprefix("bson-ejson-").removesuffix("_261")
            step, = program.steps
            self.assertEqual(step.request, self.steps[name].request)
            expected = step.expect.fields["value"]
            self.assertFalse(expected["accepted"])
            with self.assertRaises(Violation):
                check(self.steps[name].expect.fields["value"], expected, {})
            with self.assertRaises(Violation):
                check(expected, {"accepted": False, "message": "other"}, {})
            if name.startswith("parse-depth-"):
                self.assertEqual(step.request["json"][491:494], '"x"')
                self.assertIn('position 491', expected["message"])

    def test_reader_legal_neighbors_preserve_bson_types(self):
        controls = {p.name.removeprefix("bson-ejson-"): p.steps[0].expect.fields["value"]["document"]
                    for p in model.reader_release() if not p.name.endswith("_261")}
        self.assertEqual(controls["parse-depth-99"], model.nested(99))
        check(controls["type-int-wrapper"], {"zipCode": {"$type": 2}}, {})
        with self.assertRaises(Violation):
            check(controls["type-int-wrapper"], {"zipCode": {"$type": Long(2)}}, {})
        for n in (-2**63 - 1, 2**63):
            self.assertIs(type(controls["fraction" + str(n)]["v"]), float)
            self.assertEqual(controls["fraction" + str(n)]["v"], float(n))

    def test_reviewed_c_boundary(self):
        render = model.histories()[1]
        request = extended_cases.prepare(render).steps[0].request
        self.assertEqual(request["source"], Binary(bsoncodec.encode(model.native(80))))
        step, = render.steps
        fake = replace(step, request={**step.request, "renderDocument": {"x": 1}})
        with patch("driver._invoke_direct") as invoke:
            with self.assertRaises(ValueError):
                driver.invoke_bson_prose(None, replace(render, steps=(fake,)))
            invoke.assert_not_called()
