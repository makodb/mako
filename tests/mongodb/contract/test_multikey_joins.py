"""Two-sided equality keys, duplicate matches and plan-sensitive nulls."""

import unittest

from mongo80 import joins, multikey_joins as cases
from mongo80.terms import Bag, Undefined, Unsupported, Violation, check


def matching(local, rows, left="a", right="b"):
    spec = {"localField": left, "foreignField": right}
    return [row["_id"] for row in joins.match(local, rows, spec, set())]


def identifiers(step, name="firstBatch"):
    return [r["_id"] for r in step.expect.fields["cursor"].fields[name]]


class MultikeyJoins(unittest.TestCase):
    def test_local_and_foreign_arrays_are_asymmetric(self):
        docs = cases.docs("b", [[1, 2], [[1, 2]], [2, 1], 1, 2, [[2, 1]], [1, 1, 1]])
        self.assertEqual(matching({"a": [1, 2]}, docs), [0, 2, 3, 4, 6])
        self.assertEqual(matching({"a": [[1, 2]]}, docs), [0, 1])
        self.assertEqual(matching({"a": [[2, 1]]}, docs), [2, 5])
        self.assertEqual(matching({"a": [1, 1, 1]}, docs), [0, 2, 3, 6])

    def test_empty_keys_and_null_are_directional(self):
        docs = cases.docs("b", [None, [], [[]], [[], None], [None], Undefined(), [Undefined()]])
        for row in ({}, {"a": None}, {"a": []}):
            self.assertEqual(matching(row, docs), [0, 3, 4, 7])
        self.assertEqual(matching({"a": [[]]}, docs), [1, 2, 3])
        with self.assertRaises(Unsupported):
            matching({"a": Undefined()}, docs)

    def test_missing_document_branch_and_scalar_in_array(self):
        rows = cases.docs("b", [[{}, {"x": 3}], [3, {"x": 3}], [3], 3, [], {}, [{"x": []}], [{"x": None}]])
        self.assertEqual(matching({"a": None}, rows, right="b.x"), [0, 3, 5, 7, 8])
        empty = [{"_id": 0, "a": None}]
        result = [i for i, row in enumerate(rows) if matching(row, empty, "b.x", "a")]
        self.assertEqual(result, [2, 3, 4, 5, 6, 7, 8])
        self.assertEqual(matching({"a": 3}, rows, right="b.x"), [0, 1])

    def test_each_foreign_document_counted_once_per_local_row(self):
        program = cases.program(*next(c for c in cases.cases() if c[0] == "repeated_direct"), 1)
        first = program.steps[2].expect.fields["cursor"].fields["firstBatch"]
        for row in first[:7]:
            members = row["matches"]
            self.assertIs(type(members), Bag)
            values = [r["_id"] for r in members.members]
            self.assertTrue({0, 1, 2}.issubset(values))
            self.assertEqual(len(set(values)), len(values))
            check(members, list(reversed(members.members)), {})
            with self.assertRaises(Violation):
                check(members, [*members.members, members.members[0]], {})

    def test_position_null_example_remains_separate(self):
        for direction in (0, 1, -1):
            p = cases.numeric_null(direction)
            self.assertEqual(sum(s.command == "createIndexes" for s in p.steps), int(bool(direction)))
            steps = [s for s in p.steps if s.command == "aggregate"]
            self.assertEqual([s.request["allowDiskUse"] for s in steps], [True, False])
            for step in steps:
                row, = step.expect.fields["cursor"].fields["firstBatch"]
                ids = [r["_id"] for r in row["matches"].members]
                self.assertEqual(ids, [0, 1, 2, 3, 4] + ([] if direction else [10, 11]))
        with self.assertRaisesRegex(Unsupported, "depends on the index"):
            matching({"a": None}, [{"_id": 1, "b": [{"x": 1}]}], right="b.0.x")

    def test_index_directions_and_continuation_keep_local_order(self):
        case = next(c for c in cases.cases() if c[0] == "path_reverse")
        for direction in (1, -1):
            plan = cases.program(*case, direction)
            index, = (s for s in plan.steps if s.command == "createIndexes")
            self.assertEqual(index.request["indexes"][0]["key"], {"a.x": direction})
            for i in [i for i, s in enumerate(plan.steps) if s.command == "getMore"]:
                first, more = plan.steps[i - 1:i + 1]
                self.assertEqual(identifiers(first) + identifiers(more, "nextBatch"), list(range(len(case[3]))))
            joined = plan.steps[-3].expect.fields["cursor"].fields["firstBatch"]
            for row in joined:
                keys = [r["_id"] for r in row["matches"]]
                self.assertNotIn(row["_id"], keys)
                self.assertEqual(keys, sorted(keys, reverse=True))
