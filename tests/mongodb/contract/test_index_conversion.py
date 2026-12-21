import unittest

import contract
from mongo80 import index_conversion as conversion
from mongo80.terms import Long, Number, Unsupported, Violation, check


class IndexConversion(unittest.TestCase):
    def test_conversion_changes_enforcement_exactly_once(self):
        m = conversion.populated("probe", [2, 2])
        before = {"name": conversion.NAME, "key": conversion.KEY}
        index = lambda: m.state.catalog.indexes[conversion.NAME]
        conversion.modify(m, unique=True)
        self.assertEqual(m.steps[-1].expect.fields["ok"], Number(0))
        self.assertEqual(index(), before)
        conversion.modify(m, prepareUnique=True, hidden=True)
        self.assertEqual(index(), before)
        conversion.modify(m, prepareUnique=True)
        prepared = {**before, "prepareUnique": True}
        self.assertEqual(index(), prepared)
        conversion.insert(m, 3, 2)
        self.assertNotIn(3, m.state.data)
        for trial in (False, True):
            conversion.modify(m, unique=True, trial=trial)
            self.assertEqual(m.steps[-1].expect.conflict_groups, ((1, 2),))
            self.assertEqual(index(), prepared)
        m.issue({"delete": m.collection, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
        conversion.modify(m, unique=True, trial=True)
        self.assertEqual(m.steps[-1].expect.fields["ok"], Number(1))
        self.assertEqual(index(), prepared)
        conversion.modify(m, unique=True)
        self.assertEqual(index(), {**before, "unique": True})
        conversion.insert(m, 3, 2)
        self.assertNotIn(3, m.state.data)

    def test_unrelated_update_does_not_add_an_entry_to_the_prepared_index(self):
        m = conversion.populated("update", [1, 1, 3])
        conversion.modify(m, prepareUnique=True)
        m.issue({"update": m.collection, "updates": [{"q": {"_id": 2}, "u": {"$set": {"x": 4}}}]})
        self.assertEqual(m.state.data[2]["x"], 4)
        m.issue({"update": m.collection, "updates": [{"q": {"_id": 3}, "u": {"$set": {"code": 1}}}]})
        self.assertEqual(m.state.data[3]["code"], 3)
        conversion.modify(m, prepareUnique=False)
        conversion.insert(m, 4, 1)
        self.assertEqual(m.state.data[4]["code"], 1)

    def test_conflict_groups_must_be_complete_with_distinct_members(self):
        failures = [s.expect for s in conversion.conflicts().steps if s.expect.conflict_groups]
        self.assertEqual(len(failures), 3)
        fields = {"ok": 0, "code": 359, "errmsg": "duplicate"}
        groups = [{"ids": [3, 2, 6]}, {"ids": [5, 1]}]
        for key in ("violations", "details"):
            check(failures[0], {**fields, key: groups}, {})
        check(failures[1], {**fields, "violations": groups}, {})
        with self.assertRaises(Violation):
            check(failures[1], {**fields, "details": groups}, {})
        check(failures[-1], {**fields, "details": groups[:1]}, {})
        for broken in ([], groups[:1], [*groups, groups[0]], [groups[0], {"ids": [1, 1]}],
                       [{"ids": [2, 3, 5]}, {"ids": [1, 6]}]):
            with self.assertRaises(Violation):
                check(failures[0], {**fields, "details": broken}, {})
        with self.assertRaises(Violation):
            check(failures[0], {**fields, "details": groups, "more": groups}, {})

    def test_options_and_c_calls(self):
        calls = conversion.client().steps
        for w, call in enumerate(calls[:2], 1):
            self.assertEqual(call.request["api"], "mongoc_write_concern_append")
            correct = {"events": [], "success": True, "options": {"writeConcern": {"w": w}}}
            check(call.expect, correct, {})
            with self.assertRaises(Violation):
                check(call.expect, {**correct, "options": {"writeConcern": {"w": Long(w)}}}, {})
        writes = [s for s in calls if s.command == "collMod"]
        self.assertEqual([s.expect.fields["success"] for s in writes], [False, True, True, True])
        for call in writes:
            self.assertNotIn("writeConcern", call.request["command"])
            event, = call.expect.fields["events"]
            self.assertEqual(event["command"].fields["writeConcern"], {"w": 1})
            self.assertIn("w", event["command"].absent)
        report = contract.coverage(command="collMod")["collMod"]["syntax"]
        row, = [r for r in report["inputs"] if r["path"] == "writeConcern.w"]
        self.assertEqual((row["sourceCell"], row["status"]), ("w", "witnessed"))
        self.assertIn(row["typeRule"], contract.rulebook())

    def test_preparation_and_final_conversion_have_separate_recovery_boundaries(self):
        plan = conversion.recovery()
        positions = [i for i, step in enumerate(plan.steps) if step.reopen_before]
        self.assertEqual(len(positions), 2)
        for i in positions:
            self.assertEqual(plan.steps[i - 1].command, "fsync")
            self.assertEqual(plan.steps[i].command, "find")
        first, last = positions
        self.assertEqual(plan.steps[first + 2].expect.conflict_groups, ((1, 3),))
        self.assertEqual(plan.steps[last + 1].command, "listIndexes")
        self.assertEqual(plan.steps[last + 2].expect.fields["n"], Number(0, True))

    def test_unsupported_flags_and_concerns(self):
        m = conversion.populated("flags", [10, 20])
        for options in ({"writeConcern": {"w": True}}, {"writeConcern": {"w": 0}}, {"dryRun": True}):
            with self.assertRaises(Unsupported):
                m.issue({"collMod": m.collection, "index": {"name": conversion.NAME, "prepareUnique": True},
                         **options})
        with self.assertRaises(Unsupported):
            conversion.modify(m, unique=1)
