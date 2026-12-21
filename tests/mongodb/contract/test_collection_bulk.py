from dataclasses import replace
import unittest

import contract
import driver_model
import sources
from mongo80 import collection_bulk as model
from mongo80.terms import Contains, Long, Unsupported, Violation, check


def execution(plan):
    return next(s for s in plan.steps if s.request["api"] == model.PREFIX + "execute").expect.fields


class CollectionBulkTests(unittest.TestCase):
    def test_unified_projection_requires_all_offsets_and_handles_absence(self):
        counts = dict.fromkeys(model.COUNTS.values(), 0)
        empty = model.unified_result(Contains(counts, ("upserted",)))
        self.assertEqual(empty["upsertedIds"], {})
        self.assertNotIn("insertedIds", empty)
        item = Contains({"index": 3, "_id": "example"})
        mixed = dict(counts, nInserted=2, nRemoved=4, nUpserted=1, upserted=[item])
        actual = model.unified_result(Contains(mixed))
        self.assertEqual(actual["upsertedIds"], {"3": "example"})
        self.assertEqual((actual["insertedCount"], actual["deletedCount"]), (2, 4))
        for bad in (counts, dict(mixed, upserted=[]), dict(mixed, nUpserted=2, upserted=[item, item])):
            with self.assertRaises(Unsupported):
                model.unified_result(Contains(bad))

    def test_all_queue_forms_and_bindings_have_public_calls(self):
        plans = contract.compile_plans("collection-bulk")
        actual = {s.request["api"] for p in plans for s in p.steps}
        header = {r["name"] for r in sources.rows("functions") if r["header"] == "mongoc-bulk-operation.h"}
        self.assertLessEqual(header | {model.CREATE}, actual)
        local = driver_model.local_plans()
        self.assertEqual({p.name for p in plans if p in local}, {p.name for p in model.local()})

    def test_reject_out_of_profile_session_and_missing_destruction(self):
        p = model.grouped(True)
        with self.assertRaisesRegex(ValueError, "collection bulk lifetime"):
            contract.validate([replace(p, steps=p.steps[:-2])], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "outside its profile"):
            contract.driver_events(p, replace(p.steps[0], rules=("client.implicit",)), set(), 0)

    def test_grouping_order_and_error_offsets(self):
        for ordered in (False, True):
            observed = execution(model.grouped(ordered))
            events = observed["events"]
            labels = ["insert", "update", "insert"]
            if not ordered:
                labels.extend(("update", "insert", "delete"))
            self.assertEqual([e["name"] for e in events], labels)
            for evt in events:
                cmd = evt["command"]
                self.assertIs(cmd.fields["ordered"], ordered)
                self.assertEqual("let" in cmd.absent, evt["name"] == "insert")
                self.assertEqual("bypassDocumentValidation" in cmd.fields, ordered)
            counts = observed["reply"].fields
            self.assertEqual([u.fields["index"] for u in counts["upserted"]], [2] if ordered else [2, 6])
            self.assertEqual([e.fields["index"] for e in counts["writeErrors"]], [4] if ordered else [4, 7])
            self.assertEqual(counts["nInserted"], 3 if ordered else 4)
            self.assertEqual(counts["nMatched"], 0)
            self.assertEqual(counts["nRemoved"], int(not ordered))
            self.assertEqual(observed["server"], Long(0))
            with self.assertRaises(Violation):
                check(counts["writeErrors"][0], {"index": 1, "code": 11000, "errmsg": "duplicate"}, {})

    def test_explicit_session_and_local_rejections_preserve_indexes(self):
        p = model.mixed()
        self.assertEqual(sum(s.expect.fields.get("queued") is False for s in p.steps), 5)
        observed = execution(p)
        cmds = [e["command"].fields for e in observed["events"]]
        self.assertEqual(len({cmd["lsid"]["id"] for cmd in cmds}), 1)
        self.assertEqual([len(cmd[name]) for cmd, name in zip(cmds, ("documents", "updates", "deletes"), strict=True)],
                         [7, 6, 4])
        self.assertEqual(observed["reply"].fields["upserted"][0].fields["index"], 10)
        self.assertEqual(observed["reply"].fields["writeErrors"], [])
        with self.assertRaises(Violation):
            check(observed["server"], Long(0), {"selectedId": Long(9)})

    def test_late_settings_and_repeated_execution_are_outside_contract(self):
        b = model.CollectionBulk("once")
        b.append("insert", doc={"_id": 3})
        with self.assertRaises(Unsupported):
            b.configure(comment="", variables={})
        b.submit()
        with self.assertRaises(Unsupported):
            b.submit()
