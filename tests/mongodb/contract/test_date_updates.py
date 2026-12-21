import unittest

import contract
from mongo80 import current_date, date_cases as cases, writes
from mongo80.terms import Kind, Long, Millis, Timestamp, Unsupported, Violation, check


def returned(date, created=None, timestamp=Timestamp(1234)):
    return {"_id": 1, "last": date, "created": date if created is None else created,
            "info": {"key": "keep", "event": timestamp}}


class DateTests(unittest.TestCase):
    def test_member_clock_bounds_and_typed_repeated_read(self):
        _, start, write, end, read = cases.timed("test", atomic=True).steps
        env = {}
        check(start.expect, {"ok": 1, "localTime": Millis(100)}, env)
        for wrong in (returned(Long(101)), returned(Millis(99)), returned(Millis(102), Millis(99)),
                      returned(Millis(101), timestamp=Millis(101)), returned(Millis(101), timestamp=Timestamp(0))):
            with self.assertRaises(Violation):
                check(write.expect.fields["value"], wrong, env)
            self.assertEqual(env, {"lower": Millis(100)})
        check(write.expect.fields["value"], returned(Millis(100), Millis(103)), env)
        with self.assertRaises(Violation):
            check(end.expect, {"ok": 1, "localTime": Millis(102)}, env)
        check(end.expect, {"ok": 1, "localTime": Millis(103)}, env)
        pattern = read.expect.fields["cursor"].fields["firstBatch"]
        check(pattern, [returned(Millis(100), Millis(103)), cases.seed()[1]], env)
        with self.assertRaises(Violation):
            check(pattern, [returned(Millis(100), Millis(102)), cases.seed()[1]], env)

    def test_multi_binds_independently_and_preserves_siblings(self):
        plan = cases.timed("test", multi=True)
        self.assertEqual(plan.steps[2].expect.fields["nModified"].value, 2)
        pattern = plan.steps[3].expect.fields["cursor"].fields["firstBatch"]
        env = {"lower": Millis(100)}
        other = {"_id": 2, "last": Millis(104), "created": Millis(106), "other": 5,
                 "info": {"event": Timestamp(1235)}}
        check(pattern, [returned(Millis(101)), other], env)
        self.assertEqual(len(env), 7)
        with self.assertRaises(Violation):
            check(plan.steps[4].expect, {"ok": 1, "localTime": Millis(105)}, env)

    def test_upsert_ids_and_image(self):
        plan = cases.timed("test", upsert=True)
        inserted = plan.steps[2].expect.fields
        self.assertEqual(inserted["nModified"].value, 0)
        self.assertEqual(inserted["upserted"][0].fields["_id"], 3)
        plan = cases.timed("test", atomic=True, upsert=True)
        self.assertEqual(plan.steps[2].expect.fields["value"]["_id"], 3)
        self.assertFalse(plan.steps[2].expect.fields["lastErrorObject"].fields["updatedExisting"])

    def test_invalid_type_has_no_partial_effect(self):
        for h in cases.histories():
            if not h.name.startswith("date_reject"):
                continue
            _, update, atomic, read = h.steps
            self.assertEqual(update.expect.fields["writeErrors"][0].fields["index"].value, 0)
            self.assertEqual(atomic.expect.fields["ok"].value, 0)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], cases.seed())

    def test_empty_modifiers_keep_counts_and_oplog_identity(self):
        insert, before, *updates, image, after, read = cases.empty().steps
        self.assertEqual(len(updates), 15)
        self.assertEqual(set(cases.EMPTY), set(writes.MODIFIERS) | writes.ARRAY | {"$currentDate"})
        for step in updates:
            self.assertEqual(step.expect.fields["n"].value, 1)
            self.assertEqual(step.expect.fields["nModified"].value, 0)
        self.assertEqual(image.expect.fields["value"], insert.request["documents"][0])
        env = {}
        record = {"ns": "empty_updates.no_changes", "ts": Timestamp(5)}
        check(before.expect.fields["cursor"].fields["firstBatch"], [record], env)
        for wrong in ([], [record, record], [{**record, "ts": Timestamp(6)}]):
            with self.assertRaises(Violation):
                check(after.expect.fields["cursor"].fields["firstBatch"], wrong, env)
        self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], cases.seed()[:1])

    def test_unmodeled_paths_types_and_repeats_are_blocked(self):
        for spec in ({"d": 1}, {"d": False}, {"d": {"$type": "other"}}, {"a.b.c": True},
                     {"_id": True}, {"a": True, "a.b": True}):
            with self.assertRaises(Unsupported):
                current_date.compile_change({"$currentDate": spec}, set())
        change = current_date.compile_change(cases.changes(), set())
        with self.assertRaises(Unsupported):
            change({"last": Kind.WALL_TIME})

    def test_driver_witnesses_check_command_and_exact_type(self):
        clients = [h for h in contract.compile_plans("date-updates") if "api" in h.steps[0].request]
        self.assertEqual(len(clients), 2)
        command = clients[0].steps[1].expect.fields["events"][0]["command"]
        self.assertEqual(command.fields["updates"][0].fields["u"], cases.changes())
        self.assertTrue(command.fields["updates"][0].fields["multi"])
        image = clients[1].steps[1].expect.fields["reply"].fields["value"]
        self.assertEqual(image["info"]["event"].kind, Kind.LOGICAL_TIME)
        self.assertEqual(image["created"].kind, Kind.WALL_TIME)
