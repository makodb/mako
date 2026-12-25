from dataclasses import replace
import unittest

import contract
import driver_model
import sources
from mongo80 import bulk_handles as handles
from mongo80.terms import Long, Unsupported, Violation, check


def method(plan, suffix):
    return next(s for s in plan.steps if s.request["api"] == handles.PREFIX + suffix)


class BulkHandleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = contract.compile_plans("bulk-handles")
        cls.plans = {p.name.removeprefix("driver-handles_"): p for p in plans}

    def test_public_header_declarations_have_named_calls(self):
        declared = {d["name"] for d in sources.rows("functions") if d["header"] == "mongoc-bulkwrite.h"}
        used = {s.request["api"] for p in self.plans.values() for s in p.steps if "bulkHandle" in s.request}
        self.assertEqual(used, declared)

    def test_bad_appends_do_not_select_a_server(self):
        offline = driver_model.local_plans()
        for key, p in self.plans.items():
            self.assertEqual(p in offline, key in ("detached", "rejections"))
        p = self.plans["rejections"]
        self.assertEqual(len([s for s in p.steps if s.expect.fields.get("appended") is False]), 3)
        check(method(p, "_execute").expect, {"events": [], "hasResult": False, "hasException": True}, {})
        with self.assertRaises(Violation):
            check(method(p, "exception_error").expect, {"events": [], "failed": True,
                                                       "message": "failure", "invalidArgument": False}, {})

    def test_rejection_after_all_appends_precedes_execute(self):
        p = self.plans["invalid_suffix"]
        first = method(p, "_append_insertone")
        self.assertEqual(first.request["repeatAppend"], 100000)
        self.assertEqual(first.expect.fields["acceptedCount"], 100000)
        last = method(p, "_append_replaceone")
        self.assertTrue(last.expect.fields["invalidArgument"])
        self.assertFalse(last.expect.fields["appended"])
        self.assertFalse(any(s.request["api"] == handles.PREFIX + "_execute" for s in p.steps))
        self.assertEqual(p.steps[-1].expect.fields["reply"].fields["n"].value, 0)
        with self.assertRaisesRegex(ValueError, "invalid bulk handle"):
            contract.validate([replace(p, steps=p.steps[:-1])], contract.rulebook(), "client")

    def test_only_successes_have_indexed_results(self):
        for name, result, count, error in (("stopped", False, 0, "0"),
                                            ("partial", True, 1, "1"),
                                            ("continued", True, 2, "0")):
            p = self.plans[name]
            step = method(p, "_execute")
            self.assertIs(step.expect.fields["hasResult"], result)
            self.assertIs(step.expect.fields["hasException"], True)
            errors = method(p, "exception_writeerrors").expect.fields["value"]
            self.assertEqual(set(errors), {error})
            with self.assertRaises(Violation):
                check(errors, {"9": {"code": 11000, "message": "duplicate", "details": {}}}, {})
            if result:
                n = method(p, "result_insertedcount").expect
                check(n, {"value": Long(count), "events": []}, {})
                with self.assertRaises(Violation):
                    check(n, {"value": Long(count + 1), "events": []}, {})
                values = method(p, "result_insertresults").expect.fields["value"]
                self.assertEqual(values, {"0": {"insertedId": 2}} if name == "partial" else None)

    def test_owned_options_and_return_values(self):
        p = self.plans["mixed"]
        execute = method(p, "_execute")
        cmd = execute.expect.fields["events"][0]["command"]
        self.assertIn("txnNumber", cmd.absent)
        getter = next(s for s in p.steps if s.request["api"] == "mongoc_client_session_get_lsid")
        self.assertEqual(cmd.fields["lsid"]["id"].name, getter.expect.fields["lsid"]["id"].name)
        self.assertFalse(cmd.fields["errorsOnly"])
        self.assertEqual(cmd.fields["comment"], {"source": "handles"})
        self.assertEqual(cmd.fields["ops"][5]["arrayFilters"], [{"x": 1}])
        self.assertLess(p.steps.index(method(p, "_updateoneopts_destroy")), p.steps.index(execute))
        self.assertLess(p.steps.index(method(p, "_destroy")), p.steps.index(method(p, "result_matchedcount")))
        listed = method(p, "result_updateresults").expect.fields["value"]
        self.assertEqual(set(listed), {"4", "5", "6", "7"})
        with self.assertRaises(Violation):
            check(method(p, "result_serverid").expect, {"value": Long(4), "events": []}, {"selectedId": Long(3)})

    def test_reject_second_submission_and_out_of_order_calls(self):
        b = handles.Bulk("bad")
        b.submit()
        for fn in (b.submit, lambda: b.setting("comment", "late"),
                   lambda: b.append("insertOne", "db.c", value={"_id": 1})):
            with self.assertRaises(Unsupported):
                fn()
        p = self.plans["mixed"]
        missing = tuple(s for s in p.steps if s.request["api"] != handles.PREFIX + "_destroy")
        with self.assertRaisesRegex(ValueError, "bulk handle lifetime"):
            contract.validate([replace(p, steps=missing)], contract.rulebook(), "client")
