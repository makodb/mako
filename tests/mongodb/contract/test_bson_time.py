from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import bson_time
from mongo80.terms import Long, Millis, ObjectId, Unsupported, Violation, check
import sources


class BsonTimeTests(unittest.TestCase):
    def setUp(self):
        self.cases = contract.local_cases()[bson_time.SUITE]

    def test_exact_extracted_api_set_is_separate_from_libmongoc(self):
        declarations = {r["name"]: r for r in sources.rows("bson_time")}
        called = {s.request["api"] for p in self.cases for s in p.steps}
        self.assertEqual(set(declarations), called)
        self.assertEqual(len(called), 10)
        self.assertEqual(declarations["bson_context_new"]["return"], "bson_context_t *")
        self.assertEqual(declarations["bson_oid_get_time_t"]["return"], "time_t")
        self.assertEqual(declarations["bson_iter_date_time"]["return"], "int64_t")
        self.assertTrue(all(s.command is None and s.expect.fields["events"] == []
                            for p in self.cases for s in p.steps))
        self.assertEqual(sum(len(p.steps) for p in self.cases), 70)

    def test_release_bytes_in_the_c_timestamp_accessor(self):
        _, parse, render, time = self.cases[4].steps
        raw = bytes.fromhex("deadbeef0000000000112233")
        self.assertEqual(int.from_bytes(raw[:4], "big", signed=True), -559038737)
        check(parse.expect.fields["value"], ObjectId(raw), {})
        check(render.expect.fields["value"], raw.hex(), {})
        check(time.expect.fields["value"], Long(3735928559), {})
        with self.assertRaises(Violation):
            check(time.expect.fields["value"], Long(-559038737), {})

    def test_unsigned_seconds_and_exact_object_id_bytes_are_both_observed(self):
        for case, n in zip(self.cases[:4], (0, 2**31 - 1, 2**31, 2**32 - 1), strict=True):
            valid, parse, render, time = case.steps
            oid = n.to_bytes(4, "big") + bytes(8)
            self.assertIs(valid.expect.fields["value"], True)
            check(parse.expect.fields["value"], ObjectId(oid), {})
            check(render.expect.fields["value"], oid.hex(), {})
            check(time.expect.fields["value"], Long(n), {})
            with self.assertRaises(Violation):
                check(time.expect.fields["value"], Long(n - 2**32), {})
            with self.assertRaises(Violation):
                check(time.expect.fields["value"], n, {})
        examples = sources.rows("oid_times")
        with self.assertRaises(Unsupported):
            bson_time.histories([{**examples[0], "milliseconds": -1}, *examples[1:]])

    def test_dates_and_integers_are_not_interchangeable(self):
        calls = self.cases[-1].steps
        self.assertEqual(calls[0].request["milliseconds"], -2**63)
        self.assertEqual(calls[-2].request["milliseconds"], 2**63 - 1)
        for append, read in zip(calls[::2], calls[1::2], strict=True):
            ms = append.request["milliseconds"]
            check(append.expect.fields["value"], {"date": Millis(int(ms))}, {})
            check(read.expect.fields["value"], ms, {})
            for wrong in (Millis(int(ms)), int(ms), float(ms)):
                with self.assertRaises(Violation):
                    check(read.expect.fields["value"], wrong, {})
            with self.assertRaises(Violation):
                check(append.expect.fields["value"], {"date": ms}, {})

    def test_native_dispatch_rejects_changed_lengths_and_numeric_widths(self):
        with patch.object(driver, "_invoke_direct") as execute:
            for plan in (self.cases[0], self.cases[-1]):
                first, *rest = plan.steps
                for amendment in ({"length": 1000}, {"api": "mongoc_init"}, {"milliseconds": 0}):
                    fake = replace(first, request={**first.request, **amendment})
                    with self.assertRaisesRegex(ValueError, "unregistered"):
                        driver.invoke_bson_time(None, replace(plan, steps=(fake, *rest)))
            execute.assert_not_called()
