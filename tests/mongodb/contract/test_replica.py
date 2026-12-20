from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
from mongo80 import replica
from mongo80.terms import Violation, check, resolve
import run
import wire


class ReplicaTests(unittest.TestCase):
    def setUp(self):
        self.plan = replica.bootstrap()
        self.member = "localhost:20001"
        self.env = {"member": self.member}
        self.ready = {"ok": 1, "isWritablePrimary": True, "hosts": [self.member],
                      "primary": self.member, "me": self.member, "setName": replica.SET_NAME,
                      "logicalSessionTimeoutMinutes": 30}

    def test_bootstrap_requires_own_member(self):
        init, hello, config, status = self.plan.steps
        member = {"_id": 0, "host": self.member}
        self.assertEqual(resolve(init.request, self.env)["replSetInitiate"]["members"], [member])
        check(hello.expect, self.ready, self.env)
        for bad in ({"me": "other:1"}, {"setName": "elsewhere"}, {"isWritablePrimary": 1},
                    {"logicalSessionTimeoutMinutes": 0}, {"hosts": []}):
            with self.assertRaises(Violation):
                check(hello.expect, {**self.ready, **bad}, self.env)
        with self.assertRaises(Violation):
            check(config.expect, {"ok": 1, "config": {"_id": replica.SET_NAME,
                                                       "members": [member, member]}}, self.env)
        with self.assertRaisesRegex(Violation, "myState"):
            check(status.expect, {"ok": 1, "set": replica.SET_NAME, "myState": 2}, self.env)

    def test_election_wait_retries_only_documented_intermediate_reply(self):
        step = self.plan.steps[1]
        pending = {"ok": 1, "isWritablePrimary": False}
        with patch.object(wire.time, "sleep") as delay, patch.object(
                wire, "observe", side_effect=[pending, self.ready, {"ok": 0}, self.ready]) as replies:
            wire.exchange(None, 1, step, self.env)
            self.assertEqual(2, replies.call_count)
            delay.assert_called_once()
            with self.assertRaises(Violation):
                wire.exchange(None, 2, step, self.env)
            self.assertEqual(3, replies.call_count)
        with patch.object(wire, "observe", return_value=pending), patch.object(
                wire.time, "monotonic", side_effect=[0, 31]), self.assertRaises(TimeoutError):
            wire.exchange(None, 1, step, self.env)

    def test_bad_setup_blocks_dependent_history(self):
        report = {"failures": [], "passedSteps": 0, "passedHistories": 0}
        child = replace(self.plan, name="dependent")
        deployment = Mock(profile="replica", port=20001)
        with patch.object(wire, "connect"), patch("builtins.print"), patch.object(
                wire, "exchange", side_effect=Violation("bad setup")) as invoke:
            run.execute("memory", [self.plan, child], deployment, report, None)
        invoke.assert_called_once()
        self.assertEqual(["dependent"], report["blocked"])
        self.assertEqual(0, report["passedHistories"])
        self.assertEqual(replica.BOOTSTRAP, report["failures"][0]["history"])
        with self.assertRaisesRegex(ValueError, "unbound handles"):
            contract.validate([replace(self.plan, profile="standalone")], contract.rulebook())

    def test_pending_predicate_cannot_mask_an_ordinary_observation(self):
        plan = contract.compile_plans()[0]
        step = replace(plan.steps[0], pending=self.plan.steps[1].pending)
        with self.assertRaisesRegex(ValueError, "invalid primary wait"):
            contract.validate([replace(plan, steps=(step,))], contract.rulebook())
