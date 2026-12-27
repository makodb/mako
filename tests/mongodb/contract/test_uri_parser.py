from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
import sources
from mongo80 import uri_parser as model
from mongo80.terms import Long, Unsupported, Violation, check


class UriParsingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("uri_cases")
        cls.plans = contract.local_cases()[model.SUITE]

    def test_all_three_registrations_and_reviewed_skips(self):
        self.assertEqual(len(self.rows), 335)
        self.assertEqual(len(self.plans), 313)
        self.assertEqual(len({p.name for p in self.plans}), len(self.plans))
        skipped = [r for r in self.rows if r["skip"]]
        self.assertEqual(len(skipped), 22)
        self.assertEqual(sum(len(r["skip"]) for r in skipped), 23)
        for row in skipped:
            with self.assertRaises(Unsupported):
                model.program(row)
        used = [r for r in self.rows if not r["skip"]]
        for r, p in zip(used, self.plans, strict=True):
            self.assertEqual((p.first, p.last, p.index), (r["first"], r["last"], r["index"]))
            self.assertTrue(p.source.endswith("/" + r["suite"]))
            self.assertEqual(len(list(driver.inputs(p))), len(p.steps))
            self.assertEqual(p.steps[0].request, {"api": "mongoc_uri_new_with_error", "uri": r["uri"]})
            self.assertEqual(p.steps[0].expect.fields["success"], r["valid"])
            self.assertEqual(p.steps[0].expect.fields.get("warned"), r.get("warning"))
            if r["valid"]:
                self.assertEqual(p.steps[-1].request, {"api": "mongoc_uri_destroy"})
                self.assertEqual(p.steps[1].expect.fields["value"], r["uri"])
            else:
                self.assertEqual(len(p.steps), 1)
            self.assertTrue(all(s.command is None and s.expect.fields["events"] == [] for s in p.steps))

    def test_validity_and_warning_are_independent(self):
        for warning in (None, False, True):
            row = next(r for r in self.rows if r["valid"] and r.get("warning") is warning and not r["skip"])
            parse = model.program(row).steps[0].expect
            result = {"success": True, "events": [], "hasError": False, "warned": bool(warning)}
            check(parse, result, {})
            if warning is None:
                check(parse, {**result, "warned": True}, {})
            else:
                with self.assertRaises(Violation):
                    check(parse, {**result, "warned": not warning}, {})
            for wrong in ({"success": False}, {"hasError": True}, {"events": [{"name": "hello"}]}):
                with self.assertRaises(Violation):
                    check(parse, {**result, **wrong}, {})

    def test_runner_exceptions_never_change_validity_or_manufacture_warnings(self):
        expected = {"dotted": 4, "negative": 4, "canonical": 5, "eager": 25}
        for exception, count in expected.items():
            rule = "client.uri_exception_" + exception
            self.assertNotIn("mandatoryReview", contract.rulebook()[rule])
            calls = [p.steps[0] for p in self.plans if rule in p.steps[0].rules]
            self.assertEqual(len(calls), count)
            for call in calls:
                self.assertTrue(call.expect.fields["success"])
                if exception == "negative":
                    self.assertTrue(call.expect.fields["warned"])
        self.assertTrue(all(p.profile == model.PROFILE for p in self.plans))

    def test_getter_types_and_order(self):
        regular, = model.options({"connectTimeoutMS": 3, "directConnection": True})
        def pattern(call):
            return call.expect.fields["value"]
        good = {"connecttimeoutms": Long(3), "directconnection": True}
        check(pattern(regular), good, {})
        for error in ({"connecttimeoutms": 4}, {"connecttimeoutms": 3.0}, {"directconnection": 1}):
            with self.assertRaises(Violation):
                check(pattern(regular), {**good, **error}, {})
        groups = [{"dc": "NY"}, {"rack": "42"}]
        _, tags = model.options({"readPreferenceTags": groups})
        check(pattern(tags), groups, {})
        with self.assertRaises(Violation):
            check(pattern(tags), groups[::-1], {})
        props = model.properties({"CANONICALIZE_HOST_NAME": False, "SERVICE_NAME": "db"})
        check(props, {"canonicalize_host_name": "false", "service_name": "db"}, {})
        with self.assertRaises(Violation):
            check(props, {"canonicalize_host_name": False, "service_name": "db"}, {})

    def test_parser_mode_has_no_uri_argument_or_client(self):
        p = next(p for p in self.plans if "srv-options" in p.name)
        original = p.steps[0]
        changed = replace(original, request={**original.request, "uri": "mongodb://localhost:30000"})
        with patch.object(driver.subprocess, "run") as execute:
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_parser("adapter", replace(p, steps=(changed, *p.steps[1:])))
            execute.assert_not_called()
        reply = SimpleNamespace(returncode=0, stdout=b"")
        with patch.object(driver.subprocess, "run", return_value=reply) as execute, \
                patch.object(driver.build_driver, "env", return_value={}):
            with self.assertRaises(driver.MalformedReply):
                driver_model.exercise_local("adapter", p)
            self.assertEqual(execute.call_args.args, (["adapter", "--parse-uri"],))
            self.assertIn(original.request["uri"].encode(), execute.call_args.kwargs["input"])
        self.assertFalse({p.name for p in self.plans} & {p.name for p in contract.compile_plans("all")})
