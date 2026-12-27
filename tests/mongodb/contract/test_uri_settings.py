from collections import Counter
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
import sources
from mongo80 import client_owners, uri_settings
from mongo80.terms import Contains, Long, MessageWording, Number, TextIncludes, Violation, check


class UriSettingsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.local_cases()[uri_settings.SUITE]
        cls.by_name = {p.name.removeprefix("uri_settings_"): p for p in cls.plans}

    def test_compressor_diagnostics_and_zero_fallback(self):
        plans = list(uri_settings.codecs())
        self.assertEqual(len(plans), 19)
        for plan in plans:
            first, names, *other = plan.steps
            result = first.expect.fields
            self.assertTrue(first.request["inspectDiagnostics"])
            self.assertEqual(bool(result["diagnostics"]), result["warned"])
            if "_level_" in plan.name:
                self.assertEqual(result["diagnostics"], [])
                self.assertEqual(len(other), 3)
                level = int(plan.name.rsplit("_", 1)[1])
                self.assertEqual(other[0].expect.fields["value"], {"zlibcompressionlevel": level})
                self.assertEqual(other[1].expect.fields["value"], level or other[1].request["fallback"])
            else:
                entries = first.request["uri"].split("=")[-1].split(",")
                kept = names.expect.fields["value"]
                self.assertEqual(len(result["diagnostics"]), len(entries) - len(kept))
                if len(result["diagnostics"]) > 1:
                    with self.assertRaises(Violation):
                        check(result["diagnostics"], result["diagnostics"][:1], {}, "collapsed warnings")

    def test_public_classifications_are_overlapping(self):
        rows = sources.rows("uri_option_types")
        self.assertEqual(len({r["option"] for r in rows}), 51)
        self.assertEqual(Counter(tuple(r["types"]) for r in rows),
                         {("int32",): 12, ("int64", "int32"): 1, ("bool",): 18, ("utf8",): 11, (): 9})
        for r in [*rows, {"option": "unknownkey", "types": []}]:
            name = r["option"]
            calls = self.by_name["types_" + name].steps
            self.assertEqual({s.request["option"].lower() for s in calls}, {name})
            for spelling in {s.request["option"] for s in calls}:
                table = {s.request["api"].removeprefix("mongoc_uri_option_is_"): s.expect.fields
                         for s in calls if s.request["option"] == spelling}
                self.assertEqual(set(table), set(uri_settings.KINDS))
                self.assertEqual({k for k, v in table.items() if v["value"]}, set(r["types"]))
                self.assertEqual(table["bool"]["warned"], name == "canonicalizehostname")

    def test_exact_export_inventory_with_uri_owners(self):
        header = next(h for h in sources.rows("client") if h["header"] == "mongoc-uri.h")
        plans = [p for group in contract.local_cases().values() for p in group]
        selected = {s.request["api"] for p in plans for s in p.steps}
        owner_calls = {s.request["api"] for p in client_owners.histories() for s in p.steps}
        self.assertEqual(set(header["exports"]) - selected,
                         {"mongoc_uri_" + k for k in ("get_write_concern", "set_write_concern",
                                                      "set_read_prefs_t", "set_read_concern")})
        self.assertTrue(set(header["exports"]) <= selected | owner_calls)

    def test_plans_use_parser_mode_and_no_event(self):
        def example(value):
            if type(value) is Contains:
                return example(value.fields)
            if type(value) is Number:
                return value.value
            if isinstance(value, MessageWording):
                return value.required
            if isinstance(value, TextIncludes):
                return " ".join(value.fragments)
            if type(value) is list:
                return [example(v) for v in value]
            if type(value) is dict:
                return {k: example(v) for k, v in value.items()}
            return value

        self.assertEqual(len(self.plans), len(self.by_name))
        self.assertEqual(len(self.plans), 348 + 19)
        self.assertEqual(sum(p.name.startswith("uri_constraints_") for p in self.plans), 138)
        for plan in self.plans:
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            self.assertTrue(all(s.command is None and s.expect.fields["events"] == [] for s in plan.steps))
            replies = [example(s.expect.fields) for s in plan.steps]
            with patch.object(driver, "invoke_parser", return_value=replies) as invoke:
                driver_model.exercise_local("parser", plan)
                invoke.assert_called_once_with("parser", plan)

    def test_width_overflow_and_warning(self):
        steps = self.by_name["wide"].steps
        stored = next(s for s in steps if s.request["api"] == "mongoc_uri_get_options")
        value = stored.expect.fields["value"]["wtimeoutms"]
        self.assertIs(type(value), Long)
        with self.assertRaises(Violation):
            check(stored.expect, {**stored.expect.fields, "value": {"wtimeoutms": int(value)}}, {})
        narrow, wide = steps[-3:-1]
        self.assertTrue(narrow.expect.fields["warned"])
        self.assertEqual(narrow.expect.fields["value"], narrow.request["fallback"])
        self.assertEqual(wide.expect.fields["value"], 2**31)
        for key, v in (("warned", False), ("value", 0), ("value", Long(narrow.request["fallback"]))):
            with self.assertRaises(Violation):
                check(narrow.expect, {**narrow.expect.fields, key: v}, {})

    def test_rejected_update_and_copy_must_preserve_values(self):
        for name, getter, bad in (("limit_heartbeatfrequencyms_low", "option_as_int32", 499),
                                  ("owned_copy", "database", "changed"),
                                  ("owned_copy", "mechanism_properties", {"service_realm": "TEST"}),
                                  ("owned_copy", "compressors", ["zstd"]),
                                  ("alias_ssl", "option_as_bool", True)):
            step = next(s for s in reversed(self.by_name[name].steps) if s.request["api"] == "mongoc_uri_get_" + getter)
            with self.subTest(name=name, getter=getter), self.assertRaises(Violation):
                check(step.expect, {**step.expect.fields, "value": bad}, {})

    def test_decode_failure_requires_null_and_warning(self):
        step, = self.by_name["unescape_7"].steps
        self.assertEqual(step.request["value"], "ab%00cd")
        self.assertEqual(step.expect.fields, {"events": [], "success": False, "value": None, "warned": True})
        for key, value in (("value", "ab"), ("success", True), ("warned", False)):
            with self.assertRaises(Violation):
                check(step.expect, {**step.expect.fields, key: value}, {})
