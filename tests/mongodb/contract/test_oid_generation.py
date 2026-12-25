"""Predicates for the public counter, time and process fields in generated ObjectIds."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import driver
import driver_tail
from mongo80 import bson_time
from mongo80.terms import GeneratedIds, Long, ObjectId, Unsupported, Violation, check


MAX = 2**24 - 1


def oid(n, process=0, time=2**31):
    return ObjectId(time.to_bytes(4, "big") + process.to_bytes(5, "big") + n.to_bytes(3, "big"))


def cycle(first):
    return {"start": Long(2**31), "end": Long(2**31 + 1), "first": oid(first),
            "preWrap": oid(MAX), "postWrap": oid(0), "last": oid(first, time=2**31 + 1),
            "advances": 2**24, "wraps": 1, "processChanges": 0, "wrapAt": 2**24 - first}


def fork(child):
    return {"start": Long(2**31), "end": Long(2**31), "before": oid(MAX), "parent": oid(0),
            "child": oid(0, child), "childNext": oid(1, child)}


class GeneratedTests(unittest.TestCase):
    def test_rollover_at_either_end_or_in_the_middle(self):
        pred = GeneratedIds("cycle")
        for first in (0, MAX, 2**22):
            check(pred, cycle(first), {})
        for key, value in (("first", oid(0)), ("preWrap", oid(MAX - 1)), ("postWrap", oid(1)),
                           ("last", oid(42, 1)), ("start", Long(2**31 + 1)), ("end", Long(2**31)),
                           ("start", 2**31), ("end", Long(2**32)), ("wrapAt", MAX), ("wraps", True),
                           ("advances", MAX), ("processChanges", 1), ("postWrap", ObjectId(bytes(11)))):
            with self.subTest(key=key), self.assertRaises(Violation):
                check(pred, {**cycle(42), key: value}, {})
        with self.assertRaises(Unsupported):
            GeneratedIds("any")

    def test_each_process_keeps_its_bytes_and_its_own_counter(self):
        for mode, child in (("fork", 1), ("cached", 0)):
            sample = fork(child)
            sample["child"], sample["childNext"] = oid(0, child << 32), oid(1, child << 32)
            pred = GeneratedIds(mode)
            check(pred, sample, {})
            for key, value in (("parent", oid(1)), ("child", oid(1, child << 32)),
                               ("childNext", oid(1, 5)), ("before", oid(MAX, 1)),
                               ("child", oid(0, child << 32, 0)), ("extra", oid(0))):
                with self.assertRaises(Violation):
                    check(pred, {**sample, key: value}, {})
            with self.assertRaises(Violation):
                check(pred, fork(1 - child), {})

    def test_fork_difference_must_have_the_same_setup_and_check_disposal(self):
        programs = {p.name: p for p in bson_time.generated()}
        plan = programs["bson-objectid-cached"]
        ok = {"events": [], "returned": True, "value": True}
        result = [ok, {**ok, "value": fork(0)}, ok]
        self.assertEqual(driver_tail.diagnose(plan, 2, result, {}), {"condition": plan.name + "_261"})
        self.assertIsNone(driver_tail.diagnose(programs["bson-objectid-checked"], 2, result, {}))
        self.assertIsNone(driver_tail.diagnose(plan, 2, result[:2], {}))
        result[2] = {**ok, "value": False}
        self.assertEqual(driver_tail.diagnose(plan, 2, result, {})["mismatch"]["step"], 3)
        changed = replace(plan, steps=programs["bson-objectid-checked"].steps)
        self.assertIsNone(driver_tail.diagnose(changed, 2, result, {}))
        with patch.object(driver, "_invoke_direct") as execute:
            with self.assertRaises(ValueError):
                driver.invoke_bson_time(None, changed)
            execute.assert_not_called()
