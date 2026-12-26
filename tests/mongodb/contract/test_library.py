from dataclasses import replace
import unittest

import c_headers
import driver
import sources
from mongo80 import encryption_options, library
from mongo80.terms import Long, Unsupported, Violation, check


class LibraryCalls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {s.name.removeprefix("driver-library-"): s for s in library.histories()}

    def test_declared_surface_and_replacements(self):
        self.assertEqual(len(self.plans), 18)
        names = {step.request["api"] for plan in self.plans.values() for step in plan.steps}
        declarations = {r["name"]: r for r in sources.rows("functions")}
        self.assertTrue(names <= declarations.keys())
        unavailable = ["mongoc_cursor_get_hint", "mongoc_cursor_set_hint"]
        c_headers.verify_symbols(declarations, unavailable)
        for changed in [unavailable[:1], [*unavailable, "mongoc_log"], [*unavailable, unavailable[-1]]]:
            with self.assertRaisesRegex(ValueError, "availability"):
                c_headers.verify_symbols(declarations, changed)
        declarations.pop("mongoc_cursor_set_server_id")
        with self.assertRaisesRegex(ValueError, "replacement"):
            c_headers.verify_symbols(declarations, unavailable)

    def test_invalid_library_input_is_rejected_before_execution(self):
        plan = self.plans["path"]
        steps = list(plan.steps)
        steps[1] = replace(steps[1], request={**steps[1].request, "mode": "create"})
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_library(None, replace(plan, steps=tuple(steps)))

    def test_unset_scan_omits_the_flag_and_requires_one_attempt(self):
        before, once, wait = (self.plans[k].steps for k in ("default-scan", "once", "wait"))
        self.assertNotIn("tryOnce", before[1].request)
        self.assertEqual({**before[1].request, "tryOnce": True}, once[1].request)
        self.assertEqual({**before[1].request, "tryOnce": False}, wait[1].request)
        self.assertEqual(before[-3].expect, once[-3].expect)
        self.assertEqual(before[-3].rules, (library.DEFAULT_SCAN,))
        value = once[-3].expect.fields["value"]
        with self.assertRaises(Violation):
            check(before[-3].expect.fields["value"], dict(value, attempts=2), {})

    def test_scan_wait_is_distinct_from_one_attempt(self):
        once, rescan = (self.plans[name].steps[-3].expect.fields["value"] for name in ("once", "wait"))
        check(once, once, {})
        sample = dict(once, attempts=2, waits=1, sleep=Long(500000))
        check(rescan, sample, {})
        for invalid in (once, dict(sample, attempts=1), dict(sample, waits=2), dict(sample, sameContext=False),
                        dict(sample, sleep=Long(0))):
            with self.assertRaises(Violation):
                check(rescan, invalid, {})

    def test_logging_routes_and_callbacks(self):
        one, two = (self.plans["default-log"].steps[i].expect.fields["value"] for i in (3, 4))
        warning = {"out": "", "err": "WARNING: contract: value=17\n"}
        message = {"out": "MESSAGE: contract: value=17\n", "err": ""}
        check(one, warning, {})
        check(two, message, {})
        for route, bad in ((one, message), (two, warning), (two, dict(message, err=message["out"]))):
            with self.assertRaises(Violation):
                check(route, bad, {})
        log = self.plans["log"].steps
        check(log[-2].expect.fields["value"], [], {})
        with self.assertRaises(Violation):
            check(log[3].expect.fields["value"], [], {})

    def test_all_legacy_calls_have_an_exact_modern_equivalent(self):
        declarations = {r["name"]: r for r in sources.rows("functions")}
        matched = set()
        for shape in encryption_options.SHAPES:
            suffix = "-".join(shape)
            old = self.plans["text-" + suffix]
            current = self.plans["string-" + suffix]
            for source, new in zip(old.steps, current.steps, strict=True):
                api = source.request["api"]
                if api != new.request["api"]:
                    target = new.request["api"]
                    self.assertEqual(declarations[api]["deprecation"], f"BSON_DEPRECATED_FOR({target})")
                    self.assertEqual(dict(source.request, api=target), new.request)
                    matched.add(api)
                self.assertEqual(source.expect, new.expect)
        self.assertEqual(len(matched), 21)

    def test_incompatible_string_modes_and_untyped_flags(self):
        for shape, flag in [(("prefix", "substring"), True), (("secondary",), True), (("prefix",), 1)]:
            with self.assertRaises(Unsupported):
                list(encryption_options.string_steps("string", shape, case_sensitive=flag, diacritic_sensitive=False))

    def test_callback_storage_must_keep_the_original_function(self):
        steps = self.plans["connect-data"].steps
        queries = [s for s in steps if s.request["api"].endswith("_get_user_data")]
        self.assertEqual([s.expect.fields["value"] for s in queries], ["first", "second", "none"])
        funcs = [s for s in steps if s.request["api"].endswith("_get_fn")]
        self.assertEqual(len(funcs), 3)
        for step in funcs:
            with self.assertRaises(Violation):
                check(step.expect.fields["value"], False, {})
