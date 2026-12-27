"""Preserve the complete set of elements without assuming sort stability."""

import unittest
from itertools import permutations

from mongo80 import array_collation as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ArrayCollation(unittest.TestCase):
    def test_only_permutations_inside_tied_groups(self):
        sort = next(cases.histories()).steps[2]
        image, missing, other = rows(sort)
        self.assertEqual(missing, {"_id": 1, "sortedArray": None})
        self.assertEqual(other, {"_id": 2, "sortedArray": None})
        for values in permutations("AaBb"):
            row = {"_id": 0, "sortedArray": [{"str": value} for value in values]}
            if set(values[:2]) == {"A", "a"}:
                check(image, row, {})
            else:
                with self.assertRaises(Violation):
                    check(image, row, {})
        with self.assertRaises(Violation):
            check(image, {"_id": 0, "sortedArray": [{"str": v} for v in "AABb"]}, {})

    def test_preserved_spelling_and_storage(self):
        for plan, client in zip(cases.histories(), stable_client.ordinary(cases.clients()), strict=True):
            inherited = plan.name.endswith("inherit")
            find, sort, old, first, new, second, remove, third, last, end = plan.steps[-10:]
            self.assertEqual(rows(find), [{"_id": 1, "elemMatch": [{"str": "A"}]},
                                          {"_id": 2, "elemMatch": [{"str": "a"}]}])
            self.assertEqual(old.expect.fields["value"], rows(find)[0])
            with self.assertRaises(Violation):
                check(old.expect.fields["value"], {"_id": 1, "elemMatch": [{"str": "a"}]}, {})
            self.assertEqual(remove.expect.fields["value"], {**rows(find)[0], "updated": True})
            self.assertTrue(same_pattern(new.expect.fields["value"], last.expect.fields["value"]))
            expected = cases.inputs()
            expected[1]["updated"] = True
            self.assertEqual(rows(first), expected)
            expected[0]["updated"] = True
            self.assertEqual(rows(second), expected)
            del expected[1]
            self.assertEqual(rows(third), expected)
            self.assertEqual(rows(end), expected[1:])
            for raw, call in zip(plan.steps[-10:], client.steps[-10:], strict=True):
                if cases.CLIENT not in call.rules:
                    self.assertEqual(call.expect.fields["rows"], rows(raw))
                    continue
                event, = call.expect.fields["events"]
                command = event["command"]
                self.assertEqual("collation" in command.absent, inherited)
                if not inherited:
                    self.assertEqual(command.fields["collation"], cases.ENGLISH)
                if raw.command == "find":
                    self.assertTrue(same_pattern(call.expect.fields["rows"], rows(raw)))
                else:
                    self.assertTrue(same_pattern(call.expect.fields["reply"], raw.expect))
