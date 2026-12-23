from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partition_admission as model, replica
from mongo80.terms import Unsupported, Violation, check


class AdmissionTests(unittest.TestCase):
    def test_identical_move_rejected_then_accepted_after_release(self):
        for case in model.CASES:
            steps = model.guarded(case).steps
            begin, failed, end, success = [i for i, s in enumerate(steps)
                                           if {model.GATE, model.DENY}.intersection(s.rules)]
            self.assertIs(steps[begin].request["allowMigrations"], False)
            self.assertIs(steps[end].request["allowMigrations"], True)
            self.assertEqual(steps[failed].request, steps[success].request)
            with self.assertRaises(Violation):
                check(steps[failed].expect, {"ok": 1}, {})
            check(steps[success].expect, {"ok": 1}, {})
            self.assertTrue(any("partition.map" in s.rules for s in steps[failed:end]))
            self.assertTrue(any("partition.merge" in s.rules for s in steps[failed:end]))
            if case == "scope":
                move, = [s for s in steps[begin:failed] if s.command == "moveChunk"]
                self.assertNotEqual(move.request["moveChunk"], steps[begin].request["setAllowMigrations"])
                self.assertTrue(move.request["moveChunk"].endswith(".other"))
                check(move.expect, {"ok": 1}, {})
            if case == "restart":
                reopen, = [s for s in steps[begin:failed] if s.reopen_before]
                self.assertEqual(reopen.preserve, ("partitionId",))

    def test_explicit_migration_concern_has_a_distinct_recipient(self):
        for w in (1, "majority"):
            for enabled in (True, False):
                plan = model.throttle(w, enabled)
                move, = [s for s in plan.steps if model.THROTTLE in s.rules]
                self.assertEqual(move.request["to"], owners.SHARD)
                self.assertEqual(move.request["writeConcern"], {"w": w})
                self.assertIs(move.request["_secondaryThrottle"], enabled)
                check(move.expect, {"ok": 1}, {})
                if enabled:
                    check(move.review.expect, {"ok": 1}, {})
                else:
                    with self.assertRaises(Violation):
                        check(move.review.expect, {"ok": 1}, {})
        for enable in (False, True, None):
            plan = model.throttle(2, enable)
            move, = [s for s in plan.steps if model.THROTTLE in s.rules]
            self.assertEqual("_secondaryThrottle" in move.request, enable is not None)
            if enable:
                check(move.expect, {"ok": 0, "code": 100, "errmsg": "unsatisfiable"}, {})
                for bad in ({"ok": 1}, {"ok": 0, "writeConcernError": {"code": 100}}):
                    with self.assertRaises(Violation):
                        check(move.expect, bad, {})
            else:
                check(move.expect, {"ok": 1}, {})
        for w, enabled in ((True, True), (3, True), (1, 1)):
            with self.assertRaises(Unsupported):
                model.throttle(w, enabled)

    def test_gate_requires_its_registered_private_pair(self):
        setup = owners.bootstrap()
        plans = [*model.histories(), model.recovery()]
        self.assertEqual(list(run.deployments([setup, *plans])), [(replica.SHARDS, [setup, p]) for p in plans])
        altered = replace(plans[0], steps=tuple(s for s in plans[0].steps if model.GATE not in s.rules))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([altered], contract.rulebook())
