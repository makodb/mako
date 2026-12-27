import unittest

from mongo80 import catalog_names, idl_callbacks, idl_inputs, measurements
from mongo80.terms import Number
import release_inputs
import sources


class Names(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}

    def check(self, name, value, state, symbol="TimeseriesOptions"):
        field, = [f for f in self.types[symbol]["fields"] if f["name"] == name]
        self.assertIn(field["validator"]["callback"], idl_callbacks.CALLBACKS)
        self.assertIs(idl_inputs.domain(field, value, self.types, {}), state)

    def test_top_level_field_constraint_has_a_separate_cross_field_rule(self):
        F = idl_inputs.Form
        for field in ("timeField", "metaField"):
            self.check(field, "time", F.CHECKED)
            self.check(field, "sub.time", F.OUTSIDE)
            self.check(field, "$extra", F.CUSTOM)
            self.assertFalse(measurements.valid({"timeseries": {**measurements.META, field: "sub.time"}}))
        self.check("timeField", "_id", F.CHECKED)
        self.check("metaField", "_id", F.OUTSIDE)
        self.assertFalse(measurements.valid({"timeseries": dict.fromkeys(measurements.META, "time")}))

    def test_engine_options_consider_only_the_named_envelope(self):
        F = idl_inputs.Form
        for value, expected in (({"wiredTiger": {}}, F.CHECKED), ({"wiredTiger": "string"}, F.OUTSIDE),
                                ({"other": {}}, F.CUSTOM), ({}, F.CUSTOM)):
            self.check("storageEngine", value, expected, "IndexOptionDefaults")

    def test_declarations_report_nested_parsers(self):
        expr = {"array": {"variant": ["RoleName", "RoleNameOrString", "string"]}}
        self.assertEqual(list(release_inputs.parsers(expr)), ["RoleName", "RoleNameOrString"])

    def test_failed_creations_and_view_change(self):
        *create, modify = catalog_names.histories(driver=False)
        for plan, (label, path, value, code, rule) in zip(create, catalog_names.FIELDS, strict=True):
            seed, bad, empty, *tail = plan.steps
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertIn(rule, bad.rules)
            if code:
                self.assertEqual(bad.expect.fields["code"], code)
            if path.startswith("timeseries."):
                self.assertEqual(tail.pop(0).request["filter"]["name"], "system.buckets.records")
            self.assertEqual(empty.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(bad.request, catalog_names.malformed(tail[0].request, path, value))
        before, read, bad, unchanged, repeated, control = modify.steps[3:9]
        self.assertEqual((before, read), (unchanged, repeated))
        self.assertEqual(bad.request, {**control.request, "viewOn": ""})
        self.assertEqual(control.request["viewOn"], "other")
        self.assertFalse(catalog_names.independent(modify, 5))
        self.assertTrue(catalog_names.independent(modify, 6))
