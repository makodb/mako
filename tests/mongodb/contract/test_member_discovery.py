from dataclasses import replace
import unittest

import contract
import reference_report
import run
import voter_target
from mongo80 import member_discovery as members, voters
from mongo80.terms import Long, Millis, Timestamp, Unsupported, Violation, check


class MemberDiscovery(unittest.TestCase):
    def test_requires_its_complete_independent_topology(self):
        self.assertIn(members.SUITE, reference_report.SERVER)
        plan, = group = run.selected(members.SUITE, members.NAME)
        self.assertEqual(plan, members.history())
        self.assertEqual(list(run.deployments(group)), [(plan.profile, group)])
        self.assertTrue(voter_target.discovery_selection(group))
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertEqual([s.command for s in plan.steps[:6]], ["hello", "replSetInitiate"] * 3)
        before, bad, after, strict, unchanged, first = plan.steps[:6]
        self.assertEqual(before, after)
        self.assertEqual(before, unchanged)
        self.assertEqual(strict.request, {**first.request, "apiVersion": "1", "apiStrict": True})
        self.assertEqual(strict.via, first.via)
        check(strict.expect, {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "unsupported"}, {})
        self.assertEqual(bad.request, {**first.request, "writeConcern": {"w": 1}})
        self.assertEqual(bad.via, first.via)
        check(bad.expect, {"ok": 0, "code": 72, "errmsg": "unsupported"}, {})
        with self.assertRaises(Violation):
            check(bad.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(first.expect, {"ok": 0, "code": 72, "errmsg": "unsupported"}, {})
        ghost = {"ok": 1., "isWritablePrimary": False, "secondary": False, "isreplicaset": True,
                 "info": "unconfigured"}
        check(plan.steps[0].expect, ghost, {})
        for bad in ({"hosts": []}, {"setName": voters.NAME}, {"info": ""}, {"clientSupportsHello": 1}):
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, {**ghost, **bad}, {})
        for bad in ([voters.bootstrap(), plan], [replace(plan, steps=plan.steps[1:])]):
            with self.assertRaisesRegex(ValueError, "member discovery"):
                list(run.deployments(bad))
        for target in ("memory", "durable"):
            with self.assertRaises(ValueError):
                voter_target.deployment(target, None, None, group)
        with self.assertRaises(Unsupported):
            members.bindings(["a", "b", "c", "a"])

    def test_advertised_winner_can_still_be_draining(self):
        base = {"ok": 1., "primary": "p", "setVersion": 1, "isWritablePrimary": False}
        snapshots = [{**base, "secondary": True} for _ in range(3)] + [{**base, "arbiterOnly": True}]
        group = voter_target.DiscoveryGroup("mongodb", None, None)
        self.assertIsNone(group.assignment(snapshots))
        snapshots[0].update(isWritablePrimary=True, secondary=False)
        self.assertEqual(group.assignment(snapshots), dict(zip(members.ROLES, range(4))))

    def test_addresses_are_configured_and_role_lists_exclude_hidden_members(self):
        addresses = ["p", "s", "h", "a"]
        env = members.bindings(addresses)
        env.update({members.VERSION.name: 3, members.AFTER.name: Timestamp(8)})
        position = {"ts": Timestamp(9), "t": Long(2)}
        latest = {"opTime": position, "lastWriteDate": Millis(42),
                  "majorityOpTime": position, "majorityWriteDate": Millis(40)}
        for command in members.COMMANDS:
            legacy = command != "hello"
            greeting = members.role(2, command)
            self.assertEqual(next(iter(greeting.request)), command)
            reply = {"ok": 1., "me": "h", "primary": "p", "hosts": ["p"], "passives": ["s"],
                     "arbiters": ["a"], "setVersion": 3, "setName": voters.NAME, "passive": True,
                     "secondary": True, "hidden": True, "buildIndexes": False, "lastWrite": latest,
                     "localTime": Millis(50), "maxBsonObjectSize": 16777216,
                     ("ismaster" if legacy else "isWritablePrimary"): False,
                     ("slaveDelay" if legacy else "secondaryDelaySecs"): Long(3)}
            check(greeting.expect, reply, env)
            earlier = {**position, "ts": Timestamp(7)}
            for bad in ({"me": "s"}, {"passives": ["s", "h"]}, {"setVersion": 4}, {"hidden": False},
                        {"arbiterOnly": False}, {"lastWrite": {**latest, "majorityOpTime": earlier}},
                        {"secondaryDelaySecs" if legacy else "slaveDelay": 3},
                        {"isWritablePrimary" if legacy else "ismaster": False}):
                with self.assertRaises(Violation):
                    check(greeting.expect, {**reply, **bad}, env)

    def test_role_checks_stay_on_their_original_members(self):
        plan = members.history()
        changed = replace(plan, steps=(*plan.steps[:-1], replace(plan.steps[-1], via="passive")))
        with self.assertRaisesRegex(ValueError, "member discovery"):
            contract.validate([changed], contract.rulebook())
