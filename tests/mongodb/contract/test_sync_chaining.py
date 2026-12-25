"""Reject incomplete or substituted evidence for chained replication."""

from dataclasses import replace
from itertools import permutations
import unittest
from unittest.mock import patch

import contract
from mongo80 import isolation_client, primary_catchup, replica, sync_chaining as model, voters
from mongo80.terms import Long, Violation, check, resolve, same_pattern
import run
import voter_target
import wire


ADDRESSES = ("localhost:27011", "localhost:27012", "localhost:27013")


class Chaining(unittest.TestCase):
    def setUp(self):
        self.setup = voters.bootstrap()
        self.plan = model.history()

    def test_private_schedule_and_restrictions(self):
        plans = run.selected(model.SUITE, None)
        self.assertEqual(list(run.deployments(plans)),
                         [(replica.VOTERS, [self.setup, plan])
                          for plan in [*model.histories(), *isolation_client.histories()]])
        group = run.selected(model.SUITE, model.NAME)
        probe = run.selected(model.SUITE, model.DISABLED)
        self.assertTrue(voter_target.chaining_selection(probe))
        self.assertEqual(probe[1].steps[:25], self.plan.steps[:25])
        self.assertNotIn(probe[1], contract.compile_plans("all"))
        self.assertTrue(same_pattern(group, [self.setup, self.plan]))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertNotIn(self.plan, contract.compile_plans("all"))
        self.assertTrue(voter_target.chaining_selection(group))
        self.assertFalse(voter_target.chaining_selection([self.setup, voters.sync_primary()]))
        for target in ("durable", "memory"):
            with self.assertRaisesRegex(ValueError, "separate private"):
                voter_target.deployment(target, None, None, group)
        for malformed in ([self.plan], [self.setup, self.plan, self.plan],
                          [self.setup, self.plan, primary_catchup.history()]):
            with self.assertRaises(ValueError):
                voter_target.chaining_selection(malformed)

    def test_producer_pauses_only_where_the_prefix_is_verified(self):
        points = [(i, s) for i, s in enumerate(self.plan.steps) if type(s) is model.Controlled]
        self.assertEqual(len(points), 4)
        for pair, (receiver, source) in enumerate((("left", "right"), ("right", "left"))):
            (start, stop), (end, restart) = points[2 * pair:2 * pair + 2]
            self.assertEqual(end - start, 4)
            self.assertEqual(stop.before, primary_catchup.pause(receiver))
            self.assertEqual(stop.request["writeConcern"]["w"], 2)
            self.assertEqual(restart.before, (primary_catchup.resume(receiver),))
            ahead, behind, request = self.plan.steps[start + 1:end]
            self.assertEqual((ahead.via, behind.via, request.via, restart.via), (source, receiver, receiver, receiver))
            self.assertIsNotNone(ahead.pending)
            self.assertEqual(ahead.pending, behind.expect)
            self.assertIsNone(behind.pending)
            self.assertEqual(request.request["replSetSyncFrom"], voters.MEMBERS[source])
            self.assertEqual(restart.expect, voters.source_status(receiver, source))
            self.assertNotIn(restart.expect, restart.pending.choices)
            self.assertTrue(all(s.command != "replSetSyncFrom" or not s.pending for s in self.plan.steps))

    def test_fixture_does_not_trust_its_name_or_a_boolean_in_place_of_a_count(self):
        rules = contract.rulebook()
        start = next(i for i, s in enumerate(self.plan.steps) if type(s) is model.Controlled)
        marker = self.plan.steps[start]
        pause, wait = marker.before
        wrong = replace(wait, request={**wait.request, "timesEntered": True})
        for control in (replace(marker, before=()), replace(marker, before=(pause, wrong)),
                        replace(marker, before=primary_catchup.pause("right"))):
            steps = self.plan.steps
            bad = replace(self.plan, steps=(*steps[:start], control, *steps[start + 1:]))
            with self.assertRaisesRegex(ValueError, "three-voter schedule"):
                contract.validate([bad], rules)
            with self.assertRaisesRegex(ValueError, "chaining"):
                voter_target.chaining_selection([self.setup, bad])
            group = voter_target.Group("mongodb", None, None, chaining=True)
            group.roles = dict(zip(voters.ROLES, range(3)))
            with patch("wire.connect") as connection, self.assertRaisesRegex(ValueError, "replication control"):
                group.transition(control)
            connection.assert_not_called()
        for options in ({}, {"catchup": True}):
            group = voter_target.Group("mongodb", None, None, **options)
            group.roles = dict(zip(voters.ROLES, range(3)))
            with self.assertRaises(ValueError):
                group.transition(marker)

    def test_configuration_version_members_and_commitment(self):
        members = [{"_id": i, "host": address, "votes": 1} for i, address in enumerate(ADDRESSES)]
        for order in permutations(range(3)):
            env = voters.bindings(ADDRESSES, dict(zip(voters.ROLES, order)))
            previous = {"_id": voters.NAME, "version": 31, "members": members[::-1],
                        "settings": {"chainingAllowed": True}}
            check(model.config(initial=True).expect, {"ok": 1, "config": previous, "commitmentStatus": True}, env)
            command = resolve(model.disable().request, env)
            self.assertIs(command["force"], False)
            new = command["replSetReconfig"]
            self.assertEqual(new["version"], 32)
            self.assertEqual(new["members"], [{k: v for k, v in m.items() if k != "votes"} for m in members])
            self.assertIs(new["settings"]["chainingAllowed"], False)
            updated = {**new, "members": members}
            reply = {"ok": 1, "config": updated, "commitmentStatus": True}
            check(model.config().expect, reply, env)
            for delta in ({"settings": {"chainingAllowed": True}}, {"version": 31}, {"version": 32.0},
                          {"version": Long(32)},
                          {"members": members[:2]}):
                with self.assertRaises(Violation):
                    check(model.config().expect, {**reply, "config": {**updated, **delta}}, env)
            with self.assertRaises(Violation):
                check(model.config().expect, {**reply, "commitmentStatus": False}, env)
            for s in self.plan.steps:
                if s.command == "replSetSyncFrom":
                    self.assertNotEqual(resolve(s.request, env)[s.command], env[s.via])

    def test_only_coherent_source_failures_get_a_diagnostic(self):
        env = voters.bindings(ADDRESSES, {"primary": 0, "left": 1, "right": 2})
        poll = model.disabled().steps[-6]

        def status(i):
            source = {"syncSourceId": i, "syncSourceHost": ADDRESSES[i] if i >= 0 else ""}
            members = [{"name": name} for name in ADDRESSES]
            members[1].update({"_id": 1, "self": True, "state": 2, "stateStr": "SECONDARY", **source})
            return {"set": replica.SET_NAME, "myState": 2, "ok": 1, "members": members, **source}

        with patch("wire.observe", return_value=status(0)) as read:
            wire.exchange(None, 29, poll, env)
            read.assert_called_once()
        for i, label in ((2, "requested secondary"), (-1, "no source")):
            with (patch("wire.observe", return_value=status(i)) as read,
                  self.assertRaisesRegex(wire.ReplyMismatch, "observed " + label)):
                wire.exchange(None, 29, poll, env)
            read.assert_called_once()
        for bad in (status(1), {**status(2), "syncSourceId": 0}, {**status(0), "myState": 1}):
            with patch("wire.observe", return_value=bad) as read, self.assertRaises(wire.ReplyMismatch) as result:
                wire.exchange(None, 29, poll, env)
            self.assertNotIn("observed", str(result.exception))
            read.assert_called_once()

    def test_only_the_marker_moves_across_the_request(self):
        for ahead in (False, True):
            p = model.paused(ahead)
            self.assertTrue(model.disabled_case(p))
            self.assertTrue(voter_target.chaining_selection([self.setup, p]))
            self.assertEqual(p.steps[:25], self.plan.steps[:25])
            start, *middle, resume = p.steps[25:-6]
            self.assertEqual(start.before, primary_catchup.pause("right"))
            self.assertEqual(resume.before, (primary_catchup.resume("right"),))
            request = middle.pop(-1 if ahead else 0)
            self.assertEqual(request.via, "right")
            self.assertEqual(request.request["replSetSyncFrom"], voters.MEMBERS["left"])
            marker, donor, requester = middle
            self.assertEqual(marker.request["writeConcern"]["w"], 2)
            self.assertEqual(donor, model.read("left", 4, catchup=True))
            self.assertEqual(requester, model.read("right", 3))
            self.assertIsNone(p.steps[-6].pending)
            self.assertEqual(p.steps[-6].expect, voters.source_status("right", "primary"))
            self.assertTrue(run.independent_tail(p, len(p.steps) - 5, chaining=True))
            self.assertTrue(run.sync_observation(p, len(p.steps)))
            changed = replace(p, steps=(*p.steps[:-1], p.steps[-6]))
            self.assertFalse(run.independent_tail(changed, len(p.steps) - 5, chaining=True))
            self.assertFalse(run.sync_observation(changed, len(p.steps)))

    def test_coherent_peer_on_the_right_follower(self):
        env = voters.bindings(ADDRESSES, {"primary": 0, "left": 1, "right": 2})
        target = {"syncSourceId": 1, "syncSourceHost": ADDRESSES[1]}
        members = [{"name": name} for name in ADDRESSES]
        members[2].update({"_id": 2, "self": True, "state": 2, "stateStr": "SECONDARY", **target})
        reply = {"set": replica.SET_NAME, "myState": 2, "ok": 1, "members": members, **target}
        for ahead in (False, True):
            s = model.paused(ahead).steps[-6]
            with patch("wire.observe", return_value=reply) as read, self.assertRaises(wire.ChainingMismatch):
                wire.exchange(None, 32, s, env)
            read.assert_called_once()
            with (patch("wire.observe", return_value={**reply, "syncSourceId": 0}),
                  self.assertRaises(wire.ReplyMismatch) as error):
                wire.exchange(None, 32, s, env)
            self.assertNotIsInstance(error.exception, wire.ChainingMismatch)

    def test_local_override_and_disabled_chaining(self):
        controls = [s for s in self.plan.steps if s.command == "setParameter"]
        self.assertEqual([(s.via, s.request[model.OVERRIDE]) for s in controls], [("right", True), ("right", False)])
        self.assertEqual([s.via for s in self.plan.steps if s.command == "getParameter"
                          and s.expect.fields[model.OVERRIDE] is True], ["right"])
        for value in (0, 1, True):
            with self.assertRaises(Violation):
                check(model.parameter("left", False).expect, {"ok": 1, model.OVERRIDE: value}, {})
        request, write, read, status = model.disabled().steps[-9:-5]
        self.assertIn("chain.ignored", status.rules)
        final = model.disabled().steps[-1]
        self.assertIn("chain.recheck", final.rules)
        self.assertTrue(final.pending)
        self.assertEqual(status.expect, final.expect)
        self.assertFalse(any("chain.ignored" in step.rules for step in self.plan.steps))
        self.assertEqual([s.command for s in (request, write, read, status)],
                         ["replSetSyncFrom", "insert", "find", "replSetGetStatus"])
        self.assertEqual(status.expect, voters.source_status("left", "primary"))
        self.assertIsNone(status.pending)
        self.assertEqual(request.request[request.command], voters.MEMBERS["right"])
