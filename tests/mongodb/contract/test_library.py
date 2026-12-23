from dataclasses import replace
import unittest

import c_headers
import driver
import sources
from mongo80 import library
from mongo80.terms import Long, Violation, check


class LibraryCalls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {s.name.removeprefix("driver-library-"): s for s in library.histories()}

    def test_declared_surface_and_replacements(self):
        self.assertEqual(len(self.plans), 7)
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
