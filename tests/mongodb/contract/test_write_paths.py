"""Distinguish numeric field names, array offsets and ambiguous index keys."""

from dataclasses import replace
import unittest

import run
from mongo80 import stable_client
from mongo80 import write_path_cases as cases, write_paths
from mongo80.terms import Unsupported, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class WritePathTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {h.name.removeprefix("write_path_"): h.steps for h in cases.histories()}

    def test_overlap_at_a_prefix_rejects_even_when_a_suffix_is_missing(self):
        for name, item, path in cases.ambiguous():
            self.assertTrue(write_paths.ambiguous({"a": item}, path))
            plan = self.plans["index_" + name]
            check(plan[1].expect, {"ok": 0, "code": 16746, "errmsg": "ambiguous"}, {})
            with self.assertRaises(Violation):
                check(plan[1].expect, {"ok": 0, "code": 171, "errmsg": "parallel"}, {})
            self.assertEqual([idx.fields["name"] for idx in rows(plan[2]).members], ["_id_"])
            check(plan[3].expect, {"ok": 1, "nrecords": 1, "nIndexes": 1, "valid": True}, {})
            self.assertEqual(rows(plan[4]), [{"_id": 1, "a": item}])

    def test_distinct_numeric_and_noncanonical_keys_can_be_indexed(self):
        for name, item, path, target in cases.controls():
            self.assertFalse(write_paths.ambiguous({"a": item}, path))
            plan = self.plans["control_" + name]
            self.assertEqual(plan[1].expect.fields["numIndexesAfter"].value, 2)
            if target is not None:
                self.assertEqual(rows(plan[-1]), rows(plan[-2]))
                self.assertEqual(rows(plan[-1]), [{"_id": 1, "a": item}])
        self.assertFalse(write_paths.ambiguous({"a": [{"1": 3}]}, "a.1"))
        self.assertTrue(write_paths.ambiguous({"a": [{"1": 3}, None]}, "a.1"))
        self.assertFalse(write_paths.ambiguous({"a": [{"0": 1}]}, "a." + "9" * 5000))

    def test_padded_and_object_forms_and_repeated_updates(self):
        for name, after, removed in (
            ("padding", [{"b": 0}, None, {"b": 2}], [{"b": 0}, None, {}]),
            ("empty", [None, None, 2], [None] * 3),
            ("slot", [2, 3], [None, 3]),
            ("object", {"b": 0, "2": {"b": 2}}, {"b": 0, "2": {}}),
            ("nested", [[1, None, 2]], [[1, None, None]]),
        ):
            plan = self.plans["address_" + name]
            self.assertEqual([s.expect.fields["nModified"].value for s in plan[1::2]], [1, 0, 1, 0])
            self.assertEqual([rows(s)[0]["a"] for s in plan[2::2]], [after, after, removed, removed])
        self.assertEqual(write_paths.modify({}, ("a", "2", "b"), 1, False, set()), {"a": {"2": {"b": 1}}})
        with self.assertRaises(Unsupported):
            write_paths.modify({"a": []}, ("a", "1000000"), 2, False, set())

    def test_item_versus_command_failure_and_atomicity(self):
        for name, offset, code in (("indexed_update", 2, 16746), ("invalid_scalar", 1, 28),
                                   ("invalid_array", 1, 28), ("invalid_null", 1, 28)):
            plan = self.plans[name]
            update, _, _, before, atomic, _, _, after = plan[offset:offset + 8]
            error = {"code": code, "errmsg": "invalid path", "index": 0}
            check(update.expect, {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [error]}, {})
            check(atomic.expect, {"ok": 0, "code": code, "errmsg": "invalid path"}, {})
            with self.assertRaises(Violation):
                check(atomic.expect, {"ok": 1, "writeErrors": [error]}, {})
            self.assertEqual(rows(before), rows(after))
            self.assertEqual(rows(after), plan[0].request["documents"])
        expected = [{"_id": 1, "a": [{}, {"b": {"0": {"0": 2}}}]}]
        self.assertEqual(rows(self.plans["indexed_update"][-1]), expected)

    def test_already_null_inference_is_separate_from_missing_and_set(self):
        for name, _, _, _ in cases.nulls():
            step = self.plans["null_" + name][1]
            self.assertEqual("path.already_null" in step.rules, name in ("slot", "nested"))
            self.assertEqual(step.expect.fields["n"].value, 1)
            self.assertEqual(step.expect.fields["nModified"].value, int(name == "field"))
        for plan in [*cases.histories(), *stable_client.ordinary(cases.clients())]:
            name = plan.name.removeprefix("driver-")
            if name.startswith(("write_path_address_", "write_path_null_")):
                n = len(plan.steps) - 1
                self.assertTrue(run.independent_tail(plan, n))
                self.assertFalse(run.independent_tail(plan, 1))
                last = replace(plan.steps[-1], request={**plan.steps[-1].request, "changed": 1})
                self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps[:-1], last)), n))

    def test_two_clear_counts_share_the_same_events_and_matched_count(self):
        expected = {"first": (6, 2, 3), "second": (6, 2, 4), "inside": (6, 2, 4),
                    "member": (4, 1, 2), "only": (4, 0, 2)}
        drivers = {h.name.removeprefix("driver-write_path_"): h.steps
                   for h in stable_client.ordinary(cases.clients())}
        for label, (selected, changed, addressed) in expected.items():
            name = "null_many_" + label
            _, step, read = self.plans[name]
            _, call, fetch = drivers[name]
            self.assertEqual(rows(read), fetch.expect.fields["rows"])
            self.assertEqual([row["_id"] for row in rows(read)], list(range(1, selected + 1)))
            self.assertEqual(step.review.rule, "path.present_clear")
            self.assertEqual(call.review.rule, "client.present_clear")
            self.assertEqual(call.expect.fields["events"], call.review.expect.fields["events"])
            self.assertEqual(call.request["api"], "mongoc_collection_update_many")
            for pred, helper, count in ((step.expect, call.expect, changed),
                                        (step.review.expect, call.review.expect, addressed)):
                ok = {"ok": 1, "n": selected, "nModified": count}
                reply = {"matchedCount": selected, "modifiedCount": count, "upsertedCount": 0}
                check(pred, ok, {})
                check(helper.fields["reply"], reply, {})
                other = addressed if count == changed else changed
                for change in ({"n": selected + 1}, {"nModified": other}, {"writeErrors": []}):
                    with self.assertRaises(Violation):
                        check(pred, {**ok, **change}, {})
                for change in ({"matchedCount": 0}, {"modifiedCount": other}, {"upsertedId": 1}):
                    with self.assertRaises(Violation):
                        check(helper.fields["reply"], {**reply, **change}, {})
        self.assertEqual([d["a"] for d in rows(self.plans["null_many_first"][-1])],
                         [[None], [None], [], {}, {"n": 1}, None])

    def test_clear_comparisons_only_at_distinguishable_positions(self):
        changed = {"null_slot", "null_nested", "address_empty", "address_nested", "address_slot"}
        mixed = {"null_many_" + label for label, _, _ in cases.mixed_nulls()}
        for plans in (cases.histories(), cases.clients()):
            probes = [(p.name.removeprefix("driver-").removeprefix("write_path_"), index)
                      for p in plans for index, step in enumerate(p.steps, 1) if getattr(step, "review", None)]
            self.assertCountEqual(probes, [(name, 8 if name.startswith("address") else 2)
                                           for name in changed | mixed])
        self.assertTrue(cases.present({"a": [{"0": None}]}, "a.0.0"))
        self.assertFalse(cases.present({"a": [{"0": None}]}, "a.0.0.b"))
        self.assertFalse(cases.present({"a": [[]]}, "a.0.0"))

    def test_ordered_insert_keeps_just_the_successful_prefix(self):
        for name, _, _ in cases.primary_conflicts():
            plan = self.plans["insert_" + name]
            self.assertEqual([doc["_id"] for doc in rows(plan[5])], [1, 2])
            self.assertEqual([doc["_id"] for doc in rows(plan[-1])], [1, 2, 3])
            self.assertEqual(plan[2].expect.fields["writeErrors"][0].fields["index"].value, 1)

    def test_driver_error_and_readback(self):
        for plan in cases.clients():
            steps = plan.steps
            if "_index_" in plan.name:
                self.assertFalse(steps[1].expect.fields["success"])
                self.assertEqual(steps[1].expect.fields["reply"].fields["code"].value, 16746)
            if "_insert_" in plan.name:
                for index, step in enumerate(steps[3:5]):
                    self.assertFalse(step.expect.fields["success"])
                    self.assertEqual(step.expect.fields["error"].fields["code"], 16746)
                    reply = step.expect.fields["reply"].fields
                    self.assertEqual(reply["writeErrors"][0].fields["index"].value, index)
                    self.assertEqual(reply["insertedCount"], index)
                self.assertEqual([row["_id"] for row in steps[-1].expect.fields["rows"]], [1, 3])
