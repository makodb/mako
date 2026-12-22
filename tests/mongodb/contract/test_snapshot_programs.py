from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import snapshot_programs as model
from mongo80.terms import Ref, Timestamp, Unsupported, Violation, check


def reads(plan):
    return [s for s in plan.steps if "client.snapshot_program" in s.rules]


def command(step):
    event, = step.expect.fields["events"]
    return event["command"]


class SnapshotPrograms(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.snapshot_cases()
        cls.rules = contract.rulebook()

    def test_source_vectors_hold_only_inputs(self):
        rows = [r for r in sources.rows("unified") if r["suite"] == model.SUITE + ".json"]
        self.assertEqual(len(rows), 13)
        self.assertEqual([r["history"] for r in rows], [p.name for p in self.plans])
        for row in sources.rows("snapshot_programs"):
            self.assertEqual(set(row), {"testIndex", "documents", "steps"})
            self.assertTrue(all(set(x) == {"name", "arguments"} for x in row["steps"]))
        sites = [s for e in sources.rows("assertions") if e["suite"] == model.SUITE + ".json"
                 for s in e["sites"] if s.get("basis", "").startswith("publishedOrder/")]
        self.assertEqual(len(sites), 8)
        self.assertTrue(all(s["kind"] == "result" and s["status"] == "modeled" for s in sites))

    def test_two_views_and_current_collection_are_independent(self):
        plan = self.plans[0]
        steps = reads(plan)
        self.assertEqual([s.expect.fields["rows"][0]["x"] for s in steps], [11, 12, 13, 11, 12])
        sessions = [command(s).fields["lsid"]["id"] for s in steps]
        self.assertNotEqual(sessions[0], sessions[1])
        self.assertEqual(sessions[:2], sessions[-2:])
        self.assertIn("readConcern", command(steps[2]).absent)
        self.assertEqual([s.request.get("alternateSession", False) for s in steps],
                         [False, True, False, False, True])
        for step in plan.steps:
            if "client.snapshot_write" in step.rules:
                self.assertNotIn("useSession", step.request)
                self.assertEqual(step.request["collectionWriteConcern"], {"w": "majority"})

    def test_first_reply_is_the_source_of_truth_for_later_reads(self):
        for plan in self.plans[:3]:
            first, other, _, later, _ = reads(plan)
            self.assertEqual(command(first).fields["readConcern"], {"level": "snapshot"})
            path = "atClusterTime" if first.command == "distinct" else "cursor.atClusterTime"
            bindings = {}
            for step, stamp in ((first, Timestamp(3 << 32)), (other, Timestamp(4 << 32))):
                check(step.expect.fields["snapshotReplies"], [{"path": path, "time": stamp}], bindings)
            rc = command(later).fields["readConcern"]
            check(rc, {"level": "snapshot", "atClusterTime": Timestamp(3 << 32)}, bindings)
            for bad in (Timestamp(4 << 32), Timestamp((3 << 32) + 1), 3 << 32):
                with self.assertRaises(Violation):
                    check(rc, {"level": "snapshot", "atClusterTime": bad}, bindings)

    def test_copy_is_effective_before_the_second_session_reads(self):
        for plan in self.plans[8:]:
            save, = [s for s in plan.steps if "saveSnapshotTime" in s.request]
            create, = [s for s in plan.steps if "reuseSnapshotTime" in s.request]
            saved = save.expect.fields["time"]
            self.assertEqual(saved, Ref("pinned_session0"))
            before = plan.steps.index(create)
            self.assertLess(plan.steps.index(save), before)
            self.assertEqual(plan.steps[before + 2].expect.fields["time"], saved)
            self.assertEqual(sum("observeSnapshot" in s.request for s in plan.steps), 1)
            for step in reads(plan):
                if step.request.get("alternateSession"):
                    self.assertEqual(command(step).fields["readConcern"]["atClusterTime"], saved)

    def test_no_free_timestamp_or_session_rebinding(self):
        plan = self.plans[8]
        initial, copied = reads(plan)[:2]
        write = next(s for s in plan.steps if "client.snapshot_write" in s.rules)
        for step, change in ((initial, {"snapshotTime": Timestamp(9)}), (copied, {"alternateSession": False}),
                             (initial, {"observeSnapshot": False}), (write, {"useSession": True})):
            amended = replace(step, request={**step.request, **change})
            bad = replace(plan, steps=tuple(amended if s is step else s for s in plan.steps))
            with self.assertRaisesRegex(ValueError, "invalid snapshot session"):
                contract.validate([bad], self.rules, "client")
        with self.assertRaises(Unsupported):
            model.Program(0).open("session2")
