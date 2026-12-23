import unittest

import contract
from mongo80 import replica, write_block as block
from mongo80.terms import Violation, check
import run


class WriteBlockTests(unittest.TestCase):
    def test_invalid_changes_leave_the_active_reason_intact(self):
        state = block.Barrier()
        state.transition(True, block.DISK)
        for name, allowed, code in ((block.MIGRATION, True, 20), (None, True, 20), (block.DISK, False, 13)):
            request, reject, rule = state.transition(True, name, permitted=allowed)
            self.assertEqual(request["$db"], "admin")
            self.assertEqual(state.reason, block.DISK)
            message = f"{block.DISK} versus {name or block.DEFAULT}"
            check(reject, {"ok": 0, "code": code, "errmsg": message}, {})
            for bad in ({"ok": 1}, {"ok": 0, "code": 371, "errmsg": message}):
                with self.assertRaises(Violation):
                    check(reject, bad, {})
            if rule == "conflict":
                with self.assertRaises(Violation):
                    check(reject, {"ok": 0, "code": 20, "errmsg": block.DISK}, {})
        state.transition(False, permitted=False)
        self.assertEqual(state.reason, block.DISK)
        state.transition(False, block.DISK)
        self.assertIsNone(state.reason)

    def test_unmatched_disable_preserves_the_original_reason_and_blocks_the_writer(self):
        state = block.Barrier()
        state.transition(True, block.MIGRATION)
        for wrong in (None, block.DISK):
            cmd, expected, status = state.transition(False, wrong)
            self.assertEqual(status, "mismatch")
            self.assertEqual(state.reason, block.MIGRATION)
            self.assertEqual("reason" in cmd, wrong is not None)
            check(expected, {"ok": 0, "code": 20, "errmsg": block.MIGRATION + " " + (wrong or block.DEFAULT)}, {})
            with self.assertRaises(Violation):
                check(expected, {"ok": 1}, {})
        state.transition(False, block.MIGRATION)
        self.assertIsNone(state.reason)
        h = next(plan for plan in block.clients() if plan.name == "driver-block-conflict")
        reads = [s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                 for s in h.steps if s.command == "find"]
        self.assertEqual(reads, [[{"_id": 1}]] * 4 + [[{"_id": 1, "value": 1}]])
        self.assertEqual([s.review.rule for s in h.steps if getattr(s, "review", None)], ["client.block_release"])

    def test_application_reads_reject_lost_writes_and_partial_effects(self):
        cases = {h.name: h for h in block.clients()}
        for method, final in (("insert", [{"_id": 1}, {"_id": 2}]),
                              ("update", [{"_id": 1, "value": 1}]), ("delete", [])):
            plan = cases["driver-block-" + method]
            reads = [s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                     for s in plan.steps if s.command == "find"]
            self.assertEqual(reads, [[{"_id": 1}], [{"_id": 1}], final])
            denial, = [s for s in plan.steps if "client.block_write" in s.rules]
            self.assertEqual(denial.command, method)
            self.assertFalse(denial.expect.fields["success"])
            issue = denial.expect.fields["error"]
            check(issue, {"domain": "server", "message": "blocked", "code": 371}, {})
            with self.assertRaises(Violation):
                check(issue, {"domain": "server", "message": "denied", "code": 13}, {})

    def test_bypass_permission_is_distinct_from_control(self):
        plan = next(h for h in block.clients() if h.name == "driver-block-permissions")
        refused = [s for s in plan.steps if "client.block_privilege" in s.rules]
        self.assertEqual([s.request["clientSlot"] for s in refused], [block.WRITER, block.OVERRIDE])
        inside = [s for s in plan.steps if "client.block_bypass" in s.rules]
        self.assertEqual([s.request["clientSlot"] for s in inside], [block.OVERRIDE])
        self.assertEqual([s.expect.fields["success"] for s in plan.steps if s.command == "insert"],
                         [True, True, False, True])

    def test_only_new_private_sets_receive_the_global_switch(self):
        plans = run.selected("write-block", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 12)
        for profile, group in groups:
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0].name, replica.SETUPS[profile])
            self.assertTrue(any(s.command == block.COMMAND for s in group[1].steps))
            self.assertEqual(profile == replica.SECURE, "api" in group[1].steps[0].request)
        self.assertTrue(set(h.name for h in contract.compile_plans("write-block"))
                        .isdisjoint(replica.SETUPS.values()))
