"""Falsify each role, identity, time window and surviving cursor independently."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import forced_stepdown as model, replica
from mongo80.terms import Long, ObjectId, Violation, check, resolve, same_pattern
import run
import wire


HOST = "localhost:27171"
PROCESS = ObjectId(b"p" * 12)
FIRST = ObjectId(bytes([1]) + b"\xff" * 11)
NEXT = ObjectId(bytes([2]) + b"\x00" * 11)


def hello(k):
    data = {"ok": 1, "me": HOST, "hosts": [HOST], "setName": replica.SET_NAME,
            "isWritablePrimary": k in (0, 5), "secondary": k not in (0, 5),
            "connectionId": 8, "topologyVersion": {"processId": PROCESS, "counter": Long(10 + k)}}
    if k != 2:
        data["primary"] = HOST
    if k in (0, 5):
        data["electionId"] = FIRST if k == 0 else NEXT
    return data


class Stepdown(unittest.TestCase):
    def setUp(self):
        self.env = {"member": HOST}
        check(model.greeting(0), hello(0), self.env)

    def test_independent_replica_per_boundary(self):
        plans = run.selected(model.SUITE, None)
        expected = [("replica", [replica.bootstrap(), p]) for p in model.histories()]
        self.assertTrue(same_pattern(list(run.deployments(plans)), expected))
        for p in model.histories():
            self.assertIn(p, contract.compile_plans("all"))
            self.assertFalse(any(s.reopen_before or s.start_before for s in p.steps))
            index, = [i for i, s in enumerate(p.steps) if s.command == "replSetStepDown"]
            self.assertEqual([s.command for s in p.steps[index - 2:index + 4]],
                             ["replSetFreeze", "hello", "replSetStepDown", "ping", "hello", "replSetGetStatus"])
            self.assertEqual(p.steps[index].request["force"], True)
            self.assertEqual(p.steps[index].request.get("secondaryCatchUpPeriodSecs"),
                             0 if p.name.endswith("_state") else None)

    def test_freeze_timer_is_measured_from_before_stepdown(self):
        with patch("run.time.monotonic", return_value=250.0):
            run.verify_unfreeze(250 - model.SECONDS + 0.01)
            for sent in (None, 251, 250 - model.SECONDS, 0):
                with self.assertRaisesRegex(Violation, "early unfreeze"):
                    run.verify_unfreeze(sent)

    def test_greeting_type_and_identity(self):
        for phase in (2, 3, 4, 5):
            expected = model.greeting(phase)
            base = hello(phase)
            check(expected, base, self.env)
            tv = base["topologyVersion"]
            changes = [{"connectionId": 9}, {"me": "another:27017"}, {"primary": HOST if phase == 2 else None},
                       {"secondary": phase == 5}, {"isWritablePrimary": phase != 5},
                       {"topologyVersion": {**tv, "counter": int(tv["counter"])}},
                       {"topologyVersion": {**tv, "processId": NEXT}},
                       {"topologyVersion": {**tv, "counter": Long(phase + 11)}}]
            if phase in (2, 5):
                changes.extend({"electionId": bad} for bad in (FIRST, ObjectId(bytes(12)), "later", None))
            for delta in changes:
                with self.assertRaises(Violation, msg=(phase, delta)):
                    check(expected, {**base, **delta}, dict(self.env))

    def test_election_can_repeat_or_skip_drain_phases_but_cannot_go_backwards(self):
        poll = tuple(model.elect())[1]
        for phases in ((5,), (2, 2, 3, 4, 5), (3, 5), (4, 4, 5)):
            with (patch("wire.observe", side_effect=[hello(k) for k in phases]) as observe,
                  patch("wire.time.sleep")):
                wire.exchange(None, 1, poll, dict(self.env))
            self.assertEqual(observe.call_count, len(phases))
        for phases in ((4, 3, 5), (3, 2, 5), (2, 0, 5), (6, 5)):
            with (patch("wire.observe", side_effect=[hello(k) for k in phases]),
                  patch("wire.time.sleep"), self.assertRaises(Violation)):
                wire.exchange(None, 1, poll, dict(self.env))

    def test_refusals_and_final_read(self):
        p = model.history("state")
        denied = [s for s in p.steps if "force.refusal" in s.rules]
        for s, code in zip(denied, (10107, 13435), strict=True):
            reply = {"ok": 0, "errmsg": "denied", "code": code, "topologyVersion": hello(2)["topologyVersion"]}
            check(s.expect, reply, self.env)
            for delta in ({"code": 95}, {"topologyVersion": hello(0)["topologyVersion"]}, {"topologyVersion": None}):
                with self.assertRaises(Violation):
                    check(s.expect, {**reply, **delta}, self.env)
        for s, keys in ((p.steps[-6], [0, 1]), (p.steps[-1], [0, 1, 3])):
            cursor = {"id": Long(0), "ns": "forced.stream_forced_state", "firstBatch": [{"_id": k} for k in keys]}
            check(s.expect, {"ok": 1, "cursor": cursor}, self.env)
            cursor["firstBatch"].append({"_id": 99})
            with self.assertRaises(Violation):
                check(s.expect, {"ok": 1, "cursor": cursor}, self.env)

    def test_one_live_cursor_per_schedule(self):
        for mode, ids in (("first", [1, 3]), ("between", [1, 2, 3])):
            plan = model.history(mode)
            reads = [s for s in plan.steps if s.command == "getMore"]
            handle = reads[0].request["getMore"]
            self.assertEqual(len(reads), len(ids) + 1)
            self.assertEqual([s.request["getMore"] for s in reads], [handle] * len(reads))
            self.assertEqual(plan.steps[-2].request["cursors"], [handle])
            batch = {"id": Long(7), "ns": "forced." + plan.name, "nextBatch": [],
                     "postBatchResumeToken": {"_data": "example"}}
            check(reads[0].pending, {"ok": 1, "cursor": batch}, {handle.name: Long(7)})
            with self.assertRaises(Violation):
                check(reads[0].pending, {"ok": 1, "cursor": {**batch, "id": Long(8)}}, {handle.name: Long(7)})
            for s, key in zip(reads[:-1], ids, strict=True):
                event, = s.expect.fields["cursor"].fields["nextBatch"]
                self.assertEqual(event.fields["fullDocument"], {"_id": key})
                self.assertEqual(resolve(s.request, {handle.name: Long(7)})["getMore"], Long(7))
                self.assertEqual("force.event" in s.rules, key in ids[-2:])

    def test_compiler_rejects_omissions_and_replacement_of_bson_types(self):
        rules = contract.rulebook()
        plan = model.history("between")
        choose = next(i for i, s in enumerate(plan.steps) if s.command == "replSetStepDown")
        down = plan.steps[choose]
        wrong = replace(down, request={**down.request, "force": 1})
        for steps in (plan.steps[:-1], (*plan.steps[:choose], wrong, *plan.steps[choose + 1:])):
            with self.assertRaisesRegex(ValueError, "forced stepdown"):
                contract.validate([replace(plan, steps=steps)], rules)
