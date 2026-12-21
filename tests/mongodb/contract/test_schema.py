import unittest

import contract
import sources
from mongo80 import schema, schema_cases as cases
from mongo80.model import Model
from mongo80.terms import Long, Unsupported, check


def valid(spec, value):
    return schema.compile_schema(spec, set())(value)


class SchemaTests(unittest.TestCase):
    def test_extracted_vocabulary_and_every_keyword_has_an_input(self):
        inventory = sources.rows("schema")
        self.assertEqual(schema.KEYWORDS, {r["keyword"] for r in inventory if not r.get("omitted")})
        self.assertEqual(schema.OMITTED, {r["keyword"] for r in inventory if r.get("omitted")})
        seen = set()

        def collect(doc, root=False):
            if type(doc) is list:
                for v in doc:
                    collect(v, root)
            if type(doc) is dict:
                for k, v in doc.items():
                    if root:
                        seen.add(k)
                    collect(v, root or k == "$jsonSchema")

        for history in cases.histories():
            for step in history.steps:
                collect(step.request)
        self.assertFalse(schema.KEYWORDS - seen)
        self.assertFalse(schema.OMITTED - seen)

    def test_type_applicability_and_scalar_equality(self):
        for alias, good, bad in (("int", 1, Long(1)), ("long", Long(1), 1), ("number", 1.0, True),
                                 ("array", [1], "s"), ("string", "x", ["x"]), ("bool", True, 1)):
            self.assertTrue(valid({"bsonType": alias}, good))
            self.assertFalse(valid({"bsonType": alias}, bad))
        self.assertTrue(valid({"minimum": 1}, "x"))
        self.assertTrue(valid({"minLength": 2}, 0))
        self.assertTrue(valid({"enum": [1]}, Long(1)))
        self.assertFalse(valid({"enum": [1]}, True))
        self.assertFalse(valid({"oneOf": [{"minimum": 1}, {"maximum": 2}]}, 1))

    def test_interval_endpoints_and_unicode(self):
        self.assertEqual([x for x in [-1, -0.5, 0, 0.25, 2.5, 3, 4] if valid(cases.interval(), x)],
                         [-0.5, 0, 2.5, 3])
        self.assertTrue(valid({"maxLength": 2}, "a😀"))
        self.assertTrue(valid(cases.text(), "a😀"))
        self.assertFalse(valid(cases.text(), "zaa"))

    def test_all_property_schemas_apply_and_dependencies_see_the_whole_object(self):
        spec = cases.object_rule()
        for item in ({"x": 1}, {"x": 1, "y": None}, {"y": None}):
            self.assertTrue(valid(spec, item))
        for item in ({}, {"x": 2}, {"x": "1"}, {"z": 0}, {"x": 1, "y": "x"}):
            self.assertFalse(valid(spec, item))
        self.assertTrue(valid(cases.dependency(), {"x": 1, "y": 80}))
        self.assertFalse(valid(cases.dependency(), {"x": 2, "y": 1}))
        self.assertFalse(valid(cases.dependency(), {"x": 1}))

    def test_tuple_length_and_schema_overflow(self):
        spec = cases.tuple_rule({"type": "boolean"})
        self.assertTrue(valid(spec, [1]))
        self.assertTrue(valid(spec, [1, "x", True]))
        self.assertFalse(valid(spec, [1, "x", 1]))
        self.assertFalse(valid(cases.tuple_rule(False), [1, "x", False]))
        self.assertTrue(valid({"items": {}, "additionalItems": False}, [1, 2, 3]))
        self.assertFalse(valid({"uniqueItems": True}, [1, Long(1)]))
        self.assertTrue(valid({"uniqueItems": True}, [True, 1]))

    def test_errors_preserve_prior_declaration(self):
        for bad in cases.invalid():
            with self.assertRaises(schema.Invalid):
                schema.compile_schema(bad, set())
        with self.assertRaises(Unsupported):
            schema.compile_schema({"pattern": "[A-Z]+"}, set())
        m = Model("syntax", "items", "catalog_syntax")
        m.issue({"create": "items", "validator": cases.field({"type": "integer"})})
        self.assertFalse(m.state.catalog.exists)
        old = cases.field({"type": "string"})
        m.issue({"create": "items", "validator": old})
        m.issue({"collMod": "items", "validator": cases.field({"$ref": "x"})})
        self.assertEqual(m.state.catalog.validator, old)
        check(m.steps[-1].expect, {"ok": 0}, {})

    def test_repair_changes_moderate_enforcement_and_restart_is_separate(self):
        for level, first in (("moderate", "still invalid"), ("strict", "old")):
            h = cases.lifecycle(level)
            self.assertEqual([s.expect.fields["cursor"].fields["firstBatch"][0]["v"]
                              for s in h.steps[4:11:2]], [first, 1, 2.5, 2.5])
        restarts = [h for h in contract.compile_plans("schema") if h in contract.compile_plans("storage")]
        self.assertEqual(restarts, [cases.lifecycle(reopen=True)])
