"""Strict comparison at the boundary between proposed and allowed histories."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from mongo80 import bucket_rewrites
from mongo80.terms import Contains, Kind, Long, same_pattern


class ProgramComparison(unittest.TestCase):
    def test_containers_keep_width_position_and_lengths(self):
        value = Contains({"a": [Long(1), (True, None)], "b": b"key"}, ("c",))
        self.assertTrue(same_pattern(value, deepcopy(value)))
        a, b = value.fields.items()
        for changed in (dict([b, a]), dict([a]), dict(value.fields, c=None),
                        dict(value.fields, a=[1, (True, None)]), dict(value.fields, a=[Long(1), (1, None)]),
                        dict(value.fields, a=[Long(1), [True, None]]), dict(value.fields, a=[Long(1)]),
                        dict(value.fields, a=[Long(1), (True, None), Kind.NONEMPTY])):
            self.assertFalse(same_pattern(value, replace(value, fields=changed)))
        self.assertFalse(same_pattern({1: "a"}, {True: "a"}))
        self.assertTrue(same_pattern(float("nan"), float("nan")))
        self.assertFalse(same_pattern(float("nan"), 0.0))

    def test_nested_patterns_obey_their_concrete_type(self):
        class Derived(int):
            pass

        class Child(dict):
            pass

        self.assertFalse(same_pattern(Derived(1), 1))
        self.assertFalse(same_pattern(1.0, 1))
        self.assertFalse(same_pattern(Child(value=1), {"value": 1}))
        self.assertTrue(same_pattern(Contains({"a": Kind.NONEMPTY}), Contains({"a": Kind.NONEMPTY})))
        self.assertFalse(same_pattern(Contains({"a": Kind.NONEMPTY}), Contains({"a": Kind.POSITIVE})))

    def test_later_member_request_is_part_of_the_independent_schedule(self):
        original = next(iter(bucket_rewrites.histories()))
        registry = contract.rulebook()
        rules = {k: registry[k] for step in original.steps for k in step.rules}
        contract.validate([original], rules)
        step = next(s for s in original.steps if s.command == "insert" and s.on_member)
        self.assertTrue(any(s.on_member for s in original.steps[:original.steps.index(step)]))
        for value in (True, Long(1), 1.0):
            changed = deepcopy(original)
            altered = changed.steps[original.steps.index(step)]
            altered.request["documents"][0]["_id"] = value
            self.assertEqual(original, changed)
            with self.assertRaisesRegex(ValueError, "config member request"):
                contract.validate([changed], rules)
        changed = deepcopy(original)
        doc = changed.steps[original.steps.index(step)].request["documents"][0]
        doc["_id"] = doc.pop("_id")
        self.assertEqual(original, changed)
        with self.assertRaisesRegex(ValueError, "config member request"):
            contract.validate([changed], rules)
        contract.validate([original], rules)
