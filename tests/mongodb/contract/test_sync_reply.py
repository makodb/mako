"""Rejections, assigned endpoints and timestamp evidence for sync source requests."""

from dataclasses import replace
import unittest
from unittest.mock import patch

from mongo80 import fields, initial_sync, member_discovery, primary_catchup, sync_chaining as chain, voters
from mongo80.terms import AppliedDelay, Kind, Long, Ref, Timestamp, Unsupported, Violation, check, resolve
import voter_target


HOSTS = ("localhost:27080", "localhost:27081", "localhost:27082")


def syncs(plan):
    return [s for s in plan.steps if s.command == "replSetSyncFrom"]


class Upstream(unittest.TestCase):
    def setUp(self):
        self.roles = {"primary": 2, "left": 0, "right": 1}
        self.env = voters.bindings(HOSTS, self.roles)

    def test_selection_requires_request_echo_and_legal_previous_source(self):
        _, local, success = syncs(voters.sync_primary())
        self.assertEqual(local.expect.fields["code"].value, 72)
        expected = success.expect
        request = resolve(success.request, self.env)
        reply = {"ok": 1, "syncFromRequested": request["replSetSyncFrom"]}
        check(expected, reply, self.env)
        for host in (self.env["right"], self.env["primary"]):
            check(expected, {**reply, "prevSyncTarget": host}, self.env)
        for bad in ({"ok": 1}, {**reply, "syncFromRequested": self.env["left"]},
                    {**reply, "prevSyncTarget": self.env["left"]}, {**reply, "prevSyncTarget": ""},
                    {**reply, "warning": ""}):
            with self.assertRaises(Violation):
                check(expected, bad, self.env)

    def test_invalid_sources_observe_the_intended_member_and_exact_code(self):
        steps = syncs(member_discovery.history())
        for host in member_discovery.HOSTS:
            self.assertTrue(fields.compatible("string", host))
            self.assertFalse(fields.compatible("integer", host))
        for bad in (Ref("discoveryHost4", Kind.STRING), Ref("discoveryHost1", Kind.INTEGER)):
            self.assertFalse(fields.compatible("string", bad))
        addresses = (*HOSTS, "localhost:27083")
        env = member_discovery.bindings(addresses)
        expected = [("primary", HOSTS[1], 95), ("passive", "absent.invalid:27017", 74),
                    ("passive", HOSTS[2], 72), ("passive", addresses[3], 72), ("arbiter", HOSTS[0], 95)]
        codes = {72: "InvalidOptions", 74: "NodeNotFound", 95: "NotSecondary"}
        for step, (via, target, code) in zip(steps, expected, strict=True):
            self.assertEqual(step.via, via)
            self.assertEqual(resolve(step.request, env), {"replSetSyncFrom": target, "$db": "admin"})
            self.assertIsNone(step.pending)
            reply = {"ok": 0, "code": code, "codeName": codes[code], "errmsg": "rejected",
                     "syncFromRequested": target}
            check(step.expect, reply, env)
            for bad in ({"code": 1}, {"code": float(code)}, {"codeName": "Other"},
                        {"syncFromRequested": addresses[0] + "1"}, {"ok": 1}):
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, **bad}, env)
        bare = {"ok": 0, "code": 95, "codeName": "NotSecondary", "errmsg": "e"}
        check(steps[0].expect, bare, env)
        self.assertTrue(all(s.review is None for s in steps[1:]))
        with self.assertRaises(Violation):
            check(steps[0].review.expect, bare, env)
        check(steps[0].review.expect, {**bare, "syncFromRequested": HOSTS[1]}, {})
        donor = syncs(initial_sync.history())[-1]
        self.assertEqual((donor.via, donor.request[donor.command]), ("left", initial_sync.NEW))
        self.assertEqual(donor.expect.fields["code"].value, 72)

    def test_only_whole_seconds_establish_lag(self):
        delay = AppliedDelay(chain.STOPPED, 11)
        for old, new in ((0, 2**32 - 1), (2**32 - 1, 0)):
            env = {chain.STOPPED.name: Timestamp(5 << 32 | old)}
            check(delay, Timestamp(16 << 32 | new), env)
            for wrong in (Timestamp(15 << 32 | new), Timestamp(4 << 32), Long(17 << 32), True):
                with self.assertRaises(Violation):
                    check(delay, wrong, env)
        with self.assertRaises(Unsupported):
            AppliedDelay(Ref("t", Kind.WALL_TIME), 11)

    def test_applied_time_and_heartbeat_must_identify_the_same_position(self):
        ts = Timestamp(50 << 32 | 5)
        bound = {"ok": 1, "myState": 2, "set": voters.NAME, "optimes": {"appliedOpTime": {"ts": ts}}}
        check(chain.applied().expect, bound, self.env)
        peer = {"state": 2, "name": self.env["right"], "optime": {"ts": ts}}
        members = [peer, {"state": 2, "name": self.env["left"], "self": True}, {"name": self.env["primary"]}]
        heard = {**bound, "members": members, "syncSourceHost": self.env["primary"],
                 "syncSourceId": 2, "optimes": {"appliedOpTime": {"ts": Timestamp(61 << 32)}}}
        check(chain.lag_status().expect, heard, self.env)
        for update in ({"syncSourceId": 0}, {"syncSourceHost": self.env["right"]}, {"optimes": bound["optimes"]},
                       {"members": [{**peer, "optime": {"ts": Timestamp(ts.value + 1)}}, *members[1:]]}):
            with self.assertRaises(Violation):
                check(chain.lag_status().expect, {**heard, **update}, self.env)

    def test_warning_contains_the_requested_host_and_threshold(self):
        plan = chain.lagged()
        self.assertTrue(voter_target.chaining_selection([voters.bootstrap(), plan]))
        attempt = syncs(plan)[-1]
        target = self.env["right"]
        message = f'requested member "{target}" is more than 10 seconds behind us'
        reply = {"ok": 1, "syncFromRequested": target, "prevSyncTarget": self.env["primary"], "warning": message}
        check(attempt.expect, reply, self.env)
        for field in ("syncFromRequested", "prevSyncTarget", "warning"):
            with self.assertRaises(Violation):
                check(attempt.expect, {k: v for k, v in reply.items() if k != field}, self.env)
        for delta in ({"prevSyncTarget": target}, {"warning": message.replace("10 seconds", "1 second")},
                      {"warning": message.replace(target, self.env["primary"])}):
            with self.assertRaises(Violation):
                check(attempt.expect, {**reply, **delta}, self.env)

    def test_stale_marker_delay_only_runs_in_the_exact_private_fixture(self):
        plan = chain.lagged()
        stop, wait, resume = [s for s in plan.steps if type(s) is chain.Controlled]
        self.assertEqual(stop.before, primary_catchup.pause("right"))
        self.assertEqual(resume.before, (primary_catchup.resume("right"),))
        self.assertEqual(wait.request["writeConcern"]["w"], 2)
        group = voter_target.Group("mongodb", None, None, chaining=True)
        group.roles = self.roles
        with patch("voter_target.time.sleep") as delay:
            for bad in (replace(wait, wait_seconds=120), replace(wait, wait_seconds=True),
                        replace(wait, wait_seconds=0), replace(wait, via="right")):
                with self.assertRaisesRegex(ValueError, "replication control"):
                    group.transition(bad)
            group.transition(wait)
            delay.assert_called_once_with(12)
