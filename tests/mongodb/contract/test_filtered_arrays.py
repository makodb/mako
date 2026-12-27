"""Check selected indices, rejected writes, image identity and C argument placement."""

from copy import deepcopy
import unittest

from mongo80 import filtered_cases, writes
from mongo80.model import Model
from mongo80.terms import Bind, Kind, Millis, Number, Ref, Unsupported, Violation, check


class FilteredArrays(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name: p.steps for p in filtered_cases.histories()}
        cls.driver = {p.name.removeprefix("driver-"): p.steps for p in filtered_cases.clients()}

    def row(self, name):
        rows = self.raw["array_" + name][-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(len(rows), 1)
        return rows[0]["a"]

    def test_all_inputs_have_actual_command_calls_and_final_reads(self):
        self.assertEqual(set(self.driver), set(self.raw))
        self.assertEqual(len(self.raw), len(list(filtered_cases.cases())))
        for name, case, image in filtered_cases.cases():
            cmd = "findAndModify" if image else "update"
            steps = self.driver[name]
            self.assertEqual(steps[-1].command, "find")
            self.assertEqual(self.raw[name][-1].command, "find")
            call, = (s for s in steps if s.command == cmd)
            event, = call.expect.fields["events"]
            fields = event["command"].fields
            self.assertEqual(call.expect.fields["success"], not case.conflict)
            if case.filters:
                self.assertEqual(call.request["opts"]["arrayFilters"], case.filters)
                if image:
                    self.assertEqual(fields["arrayFilters"], case.filters)
                    self.assertEqual(fields["update"], case.update)
                else:
                    self.assertNotIn("arrayFilters", fields)
                    self.assertIn("arrayFilters", event["command"].absent)
                    self.assertEqual(fields["updates"][0].fields["arrayFilters"], case.filters)

    def test_independent_matches_at_each_depth(self):
        self.assertEqual(self.row("cube"), [[[2, 3], [4]], [[5]]])
        self.assertEqual(self.row("matrix"), [[2, 1], [], [1, 2, 2]])
        self.assertEqual(self.row("empty"), [])
        for key, expected in (("named", [[7, 10, 11], [10], [], [11]]),
                              ("all_then_named", [[7, 7, 8], [9], [], [8]]),
                              ("named_then_all", [[14, 16, 18], [10], [], [18]])):
            self.assertEqual([part["scores"] for part in self.row(key)], expected)

    def test_outer_filter_and_logical_expression(self):
        self.assertEqual(self.row("and"), [0, 2, 3, 4])
        self.assertEqual(self.row("or"), [2, 2, 2, 2])
        self.assertEqual(self.row("nor"), [0, 1, 3, 4])
        self.assertEqual(self.row("french_1"), ["seen"] * 4 + ["bar"])
        self.assertEqual(self.row("french_2"), ["seen", "cafe", "seen", "CAFE", "bar"])
        self.assertEqual(self.row("french_3"), ["seen", "cafe", "CAFÉ", "CAFE", "bar"])

    def test_count_documents_and_keep_numeric_and_boolean_types_distinct(self):
        for key, n, modified in (("multiple", 5, 3), ("no_change", 1, 0), ("set_type", 1, 1),
                                 ("insert_only_existing", 1, 0), ("unset_missing", 1, 0)):
            predicate = self.raw["array_" + key][-2].expect
            check(predicate, {"ok": 1, "n": n, "nModified": modified}, {})
            with self.assertRaises(Violation):
                check(predicate, {"ok": 1, "n": n, "nModified": 6}, {})
        self.assertIs(self.row("set_type")[1], True)
        self.assertFalse(writes.same_doc({"a": [1]}, {"a": [True]}))

    def test_distinguish_array_slots_and_element_fields(self):
        self.assertEqual(self.row("unset_some"), [0, None, 1, None, None])
        self.assertEqual(self.row("unset_child"), [{"x": 1}, {"x": 2, "v": 8}, {"x": 1}])
        self.assertEqual(self.row("push_each_some"), [[8, 3, 0], [1, 2], [8, 3, 0], []])
        self.assertEqual(self.row("pullAll_some"), [[1], [1, 2], [], []])
        self.assertEqual(self.row("set_add_some"), [{"x": 1, "v": [3]}, {"x": 1, "v": [3]}, {"x": 2, "v": []}])
        self.assertEqual(self.row("bit_some"), [0, 10, 1, 14, 10])

    def test_disjoint_merges_and_preimage_selection(self):
        self.assertEqual(self.row("two_modifiers"), [{"x": 2, "v": 7}, {"x": 2, "v": 5}])
        self.assertEqual(self.row("sibling")[1]["b"][0], {"y": 0, "c": 1, "d": 2})
        self.assertEqual([row["b"][0]["c"] for row in self.row("outer_disjoint")], [2, 1])
        self.assertEqual([row["c"] for row in self.row("inner_disjoint")[1]["b"]], [1, 2])

    def test_conflicting_updates_leave_earlier_elements_unchanged(self):
        for label in ("late_collision", "intersect", "same_field"):
            for image in ("", "after_"):
                name = "array_" + image + label
                before, step, after = self.raw[name]
                self.assertEqual(before.request["documents"], after.expect.fields["cursor"].fields["firstBatch"])
                call = self.driver[name][-2].expect.fields
                self.assertFalse(call["success"])
                if image:
                    response = {"ok": 0, "code": 40, "errmsg": "conflict"}
                    check(step.expect, response, {})
                    check(call["reply"], response, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {**response, "value": None}, {})
                else:
                    error = {"index": 0, "code": 40, "errmsg": "conflict"}
                    response = {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [error]}
                    check(step.expect, response, {})
                    check(call["reply"], {"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 0,
                                          "writeErrors": [error]}, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {**response, "nModified": 1}, {})
        self.assertEqual(self.row("late_collision"), [{"x": 1, "v": 1}, {"x": 2, "v": 2}])

    def test_before_new_and_inserted_images(self):
        before = self.raw["array_before_matrix"][-2].expect
        after = self.raw["array_after_matrix"][-2].expect
        for pattern, value in ((before, [[0, 1], [], [1, 0, 0]]), (after, self.row("matrix"))):
            check(pattern, {"ok": 1, "lastErrorObject": {"n": 1, "updatedExisting": True},
                            "value": {"_id": 1, "a": value}}, {})
        for op in ("set", "setOnInsert"):
            name = "upsert_" + op + "_some"
            value = {"_id": 1, "a": [{"x": 1, "v": 3}, {"x": 2}, {"x": 1, "v": 3}]}
            self.assertEqual(self.row(name), value["a"])
            step = self.raw["array_" + name][0]
            check(step.expect, {"ok": 1, "n": 1, "nModified": 0, "upserted": [{"index": 0, "_id": 1}]}, {})
            status = {"n": 1, "updatedExisting": False, "upserted": 1}
            image = self.raw["array_after_" + name][0].expect
            check(image, {"ok": 1, "value": value, "lastErrorObject": status}, {})
            with self.assertRaises(Violation):
                check(image, {"ok": 1, "value": value, "lastErrorObject": {**status, "updatedExisting": True}}, {})

    def test_generated_times_are_bound_per_position_and_reread(self):
        steps = self.driver["array_after_clock_some"]
        a = steps[-2].expect.fields["reply"].fields["value"]["a"]
        b = steps[-1].expect.fields["rows"][0]["a"]
        self.assertEqual(a[1], {"x": 2})
        self.assertEqual(b[1], {"x": 2})
        for i in (0, 2):
            self.assertIs(type(a[i]["when"]), Bind)
            self.assertEqual(a[i]["stamp"].kind, Kind.LOGICAL_TIME)
            self.assertEqual(b[i]["stamp"], Ref(a[i]["stamp"].name))
            state = {}
            check(a[i]["when"], Millis(5), state)
            check(b[i]["when"], Millis(5), state)
            with self.assertRaises(Violation):
                check(b[i]["when"], Millis(6), state)
        self.assertNotEqual(a[0]["when"].name, a[2]["when"].name)

    def test_missing_or_ambiguous_predicate_does_not_compile(self):
        m = Model("guard", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "a": [0, 1]}]})
        before = deepcopy(m.state.data)
        for invalid in ([], [{"i": 0}, {"i": 1}], [{"i": 0, "j": 1}], [{"i": 0}, {"j": 1}], [{"I": 1}],
                        [{"i": 0}, {"x": {"$gte": 0}}], [{"$or": [{"i": 0}, {"j": 1}]}]):
            op = {"q": {}, "u": {"$set": {"a.$[i]": 5}}, "arrayFilters": invalid}
            with self.assertRaises(Unsupported):
                m.issue({"update": "c", "updates": [op]})
            self.assertEqual(m.state.data, before)
            self.assertEqual(len(m.steps), 1)
