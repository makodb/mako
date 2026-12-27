from dataclasses import replace
from pathlib import Path
import signal
import tempfile
from threading import Barrier, Lock
import unittest
from unittest.mock import Mock, patch
from urllib.parse import parse_qs, urlsplit

import contract
import driver
import run
import targets
import voter_target
import wire
from mongo80 import fields, replica, voters
from mongo80.terms import Long, Unsupported, Violation, check, resolve

ADDRESSES = ("localhost:10001", "localhost:10002", "localhost:10003")


def hello(i, elected):
    return {"ok": 1, "setName": replica.SET_NAME, "hosts": list(reversed(ADDRESSES)),
            "isWritablePrimary": i == elected, "secondary": i != elected,
            "me": ADDRESSES[i], "primary": ADDRESSES[elected]}


class VoterTests(unittest.TestCase):
    def test_all_election_winners_have_exact_membership(self):
        for winner in range(3):
            responses = [hello(i, winner) for i in range(3)]
            roles = voters.assignment(responses)
            self.assertEqual(roles["primary"], winner)
            bindings = voters.bindings(ADDRESSES, roles)
            for role, index in roles.items():
                pattern = voters.hello(role).expect
                check(pattern, responses[index], bindings)
                for field in ({"me": ADDRESSES[(index + 1) % 3]}, {"primary": ADDRESSES[(winner + 1) % 3]},
                              {"hosts": [ADDRESSES[0]] * 3}, {"secondary": index == winner}):
                    with self.assertRaises(Violation):
                        check(pattern, {**responses[index], **field}, bindings)
        with self.assertRaises(Unsupported):
            voters.bindings(ADDRESSES, dict.fromkeys(voters.ROLES, 0))

    def test_transient_discovery_is_narrow(self):
        self.assertIsNone(voters.assignment([{"ok": 1, "isWritablePrimary": False}] * 3))
        trial = [hello(i, 1) for i in range(3)]
        trial[0].pop("primary")
        self.assertIsNone(voters.assignment(trial))
        for bad in ({"ok": 0}, {"ok": 1}, {"isWritablePrimary": 0, "ok": 1},
                    {**hello(0, 0), "secondary": True}, hello(0, 0), {**hello(0, 1), "setName": "other"}):
            with self.assertRaises(Violation):
                voters.assignment([bad, *trial[1:]])

    def test_exact_local_status_and_peer_heartbeat_independence(self):
        env = voters.bindings(ADDRESSES, {"primary": 2, "left": 0, "right": 1})
        pattern = voters.status("left").expect
        members = [{"name": ADDRESSES[0], "self": True, "state": 2, "stateStr": "SECONDARY"},
                   {"name": ADDRESSES[1]}, {"name": ADDRESSES[2]}]
        reply = {"ok": 1, "members": members, "set": replica.SET_NAME, "myState": 2}
        check(pattern, reply, env)
        with self.assertRaises(Violation):
            check(pattern, {**reply, "myState": 1}, env)
        members[-1]["self"] = False
        with self.assertRaises(Violation):
            check(pattern, reply, env)

    def test_write_and_follower_visibility(self):
        first, primary, follower, denied, *_ = voters.replicated().steps
        self.assertEqual(first.request["writeConcern"]["w"], 3)
        with self.assertRaises(Violation):
            check(first.expect, {"ok": 1, "n": 1, "writeConcernError": {"code": 64}}, {})
        self.assertEqual(follower.request["$readPreference"], {"mode": "secondary"})
        self.assertNotIn("$readPreference", primary.request)
        with self.assertRaises(Violation):
            check(denied.expect, {"ok": 1, "n": 1}, {})
        rows = first.request["documents"]
        for pattern, data in ((follower.pending, []), (follower.expect, rows)):
            cursor = {"id": Long(0), "ns": "voting.events", "firstBatch": data}
            check(pattern, {"ok": 1, "cursor": cursor}, {})
            with self.assertRaises(Violation):
                check(pattern, {"ok": 1, "cursor": {**cursor, "firstBatch": [{"_id": 2}]}}, {})

    def test_three_member_bootstrap_and_driver_target_selection(self):
        setup = voters.bootstrap()
        request = resolve(setup.steps[0].request, voters.bindings(ADDRESSES))
        self.assertEqual(request["replSetInitiate"]["members"],
                         [{"_id": i, "host": name} for i, name in enumerate(ADDRESSES)])
        client = voters.client()
        uri = urlsplit(driver.connection_string((10003, 10001, 10002), client, None))
        self.assertEqual(set(uri.netloc.split(",")), set(ADDRESSES))
        self.assertEqual(parse_qs(uri.query)["directConnection"], ["false"])
        self.assertEqual(parse_qs(uri.query)["replicaSet"], [replica.SET_NAME])
        for invalid in (27017, (27017,) * 3, (1, 2, -1)):
            with self.assertRaises(ValueError):
                driver.connection_string(invalid, client, None)
        targeted = run.selected("voters", client.name)
        self.assertEqual([p.name for p in targeted], [setup.name, client.name])
        with self.assertRaises(ValueError):
            list(run.deployments(targeted[::-1]))
        with self.assertRaises(ValueError):
            contract.validate([replace(setup, profile="standalone")], contract.rulebook())

    def test_failed_startup_cleans_up_all_owned_members(self):
        with tempfile.TemporaryDirectory() as tmp, patch("voter_target.subprocess.Popen") as launch:
            procs = [Mock() for _ in range(3)]
            for proc in procs:
                proc.poll.return_value = None
            launch.side_effect = procs
            group = voter_target.Group("mongodb", "private", Path(tmp))
            with patch.object(group, "ready", side_effect=RuntimeError("unavailable")):
                with self.assertRaises(targets.StartupError):
                    group.__enter__()
            self.assertEqual(group.nodes, {})
            for proc in procs:
                proc.terminate.assert_called_once()
                proc.wait.assert_called_once()

    def test_voters_overlap_the_foreground_in_two_bounded_workers(self):
        voting = list(run.deployments(run.selected("voters", None)))
        foreground = next(run.deployments(run.selected("graph", None)))
        groups = [voting[0], foreground, *voting[1:]]
        sync = Barrier(3, timeout=10)
        seen, lock = [], Lock()
        active = 0

        def evaluate(target, binary, profile, group, report, adapter):
            nonlocal active
            if profile == replica.VOTERS:
                with lock:
                    active += 1
                    self.assertLessEqual(active, 2)
                    seen.append(group[-1].name)
                    overlap = len(seen) <= 2
                if overlap:
                    sync.wait()
                with lock:
                    active -= 1
            else:
                sync.wait()
            report["passedHistories"] = len(group)
            report["passingWitnesses"] = {group[-1].name: 1}

        with patch.object(run, "run_group", evaluate):
            report = run.evaluate_groups("durable", None, groups, None)
        self.assertCountEqual(seen, [group[-1].name for _, group in voting])
        self.assertEqual(report["passedHistories"], sum(len(group) for _, group in groups))
        self.assertEqual(list(report["passingWitnesses"]), [group[-1].name for _, group in groups])

    def test_raft_diagnostics_are_neither_address_nor_readiness(self):
        with tempfile.TemporaryDirectory() as tmp:
            group = voter_target.Group("durable", "private", Path(tmp))
            group.nodes[0] = Mock()
            group.nodes[0].poll.return_value = None
            directory = group.data / "0"
            directory.mkdir()
            log = directory / "startup.log"
            signal = f"MAKO_MONGODB_LISTEN=127.0.0.1:{group.ports[0]}"
            log.write_text("debug diagnostic\n" + signal + "\n")
            self.assertEqual(group.notification("LISTEN", [0], timeout=0), 0)
            for line in (signal, "debug " + signal + "\n", signal + "1\n"):
                log.write_text(line)
                with self.assertRaises(RuntimeError):
                    group.notification("LISTEN", [0], timeout=0)

    def test_handoff_keeps_initial_slots_and_locks_out_two_candidates(self):
        h = voters.handoff()
        invalid = [(i, s) for i, s in enumerate(h.steps) if "voter.period" in s.rules]
        self.assertEqual(len(invalid), 2)
        for (index, step), (catchup, code) in zip(invalid, ((20, 2), ("STR", 14))):
            self.assertEqual(step.request["secondaryCatchUpPeriodSecs"], catchup)
            self.assertEqual(h.steps[index + 1], voters.hello("primary"))
            check(step.expect, {"ok": 0, "code": code, "errmsg": "rejected"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 16 - code, "errmsg": "rejected"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        seen = [s for s in h.steps if "voter.successor" in s.rules]
        self.assertEqual([s.via for s in seen], ["right", "primary", "left"])
        env = voters.bindings(ADDRESSES, {"primary": 0, "left": 1, "right": 2})
        for step, slot in zip(seen, (2, 0, 1)):
            check(step.expect, hello(slot, 2), env)
            with self.assertRaises(Violation):
                check(step.expect, hello(slot, 1), env)
        old, new = [s for s in h.steps if s.command == "insert"]
        self.assertEqual((old.via, new.via), ("primary", "right"))
        rows = old.request["documents"] + new.request["documents"]
        for step in h.steps[-3:]:
            self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], rows)
            self.assertEqual("$readPreference" in step.request, step.via != "right")
        deployments = list(run.deployments(run.selected("voters", None)))
        self.assertIn((replica.VOTERS, [voters.bootstrap(), h]), deployments)
        self.assertNotIn(h, deployments[0][1])

    def test_restart_preserves_identity_and_never_touches_other_members(self):
        plan = voters.loss()
        deployments = list(run.deployments(run.selected("voters", None)))
        self.assertIn((replica.VOTERS, [voters.bootstrap(), plan]), deployments)
        stop, start = [s for s in plan.steps if s.member_event]
        with tempfile.TemporaryDirectory() as tmp:
            group = voter_target.Group("durable", "unused", Path(tmp))
            group.roles = {"primary": 2, "left": 0, "right": 1}
            owned = {i: Mock() for i in range(3)}
            group.nodes = dict(owned)
            owned[0].poll.return_value = None
            owned[0].wait.return_value = -signal.SIGKILL
            for step in (start, replace(stop, via="right")):
                with self.assertRaises(ValueError):
                    group.transition(step)
            group.transition(stop)
            self.assertNotIn(0, group.nodes)
            owned[0].kill.assert_called_once()
            owned[0].wait.assert_called_once()
            with self.assertRaises(ValueError):
                group.transition(stop)
            with patch.object(group, "launch") as launch, patch.object(group, "ready") as ready:
                group.transition(start)
                launch.assert_called_once_with(0, False)
                ready.assert_called_once_with(0)
            for i in (1, 2):
                self.assertEqual(owned[i].mock_calls, [])

    def test_timeout_is_distinct_from_write_failure_or_unsatisfiable_quorum(self):
        step = next(s for s in voters.loss().steps if "voter.timeout" in s.rules)
        error = {"code": 64, "errmsg": "timeout", "errInfo": {"writeConcern": step.request["writeConcern"]}}
        reply = {"ok": 1, "n": 1, "writeConcernError": error}
        check(step.expect, reply, {})
        for wrong in ({"ok": 1, "n": 1}, {**reply, "n": 0}, {**reply, "writeErrors": []},
                      {**reply, "writeConcernError": {**error, "code": 100}},
                      {**reply, "writeConcernError": {**error, "errInfo": {}}}):
            with self.assertRaises(Violation):
                check(step.expect, wrong, {})

    def test_returning_member_may_lag_but_must_keep_journaled_prefix(self):
        step = next(s for s in voters.loss().steps if "voter.catchup" in s.rules)
        def batch(*ids):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "voting.catchup",
                                         "firstBatch": [{"_id": i} for i in ids]}}
        for data in (batch(1), batch(1, 2)):
            check(step.pending, data, {})
        check(step.expect, batch(1, 2, 3), {})
        for invalid in (batch(), batch(1, 3), batch(2, 3), batch(1, 2, 3)):
            with self.assertRaises(Violation):
                check(step.pending, invalid, {})

    def test_expired_freeze_cannot_earn_handoff_credit(self):
        with tempfile.TemporaryDirectory() as tmp:
            group = voter_target.Group("durable", "unused", Path(tmp))
            group.roles = {"primary": 2, "left": 0, "right": 1}
            steps = voters.handoff().steps
            with patch("voter_target.time.monotonic", return_value=10):
                for s in steps:
                    if "voter.freeze" in s.rules or "voter.step_down" in s.rules:
                        group.select(s, {})
            self.assertEqual(group.exclusions, {"primary": 130, "left": 190})
            successor = next(s for s in steps if "voter.successor" in s.rules)
            with patch("voter_target.time.monotonic", return_value=130):
                with self.assertRaises(TimeoutError):
                    group.verify_window(successor)

    def test_maintenance_queue_and_second_client_have_their_own_deployment(self):
        plan = voters.maintenance()
        chosen = run.selected("voter-maintenance", None)
        self.assertEqual(chosen, [voters.bootstrap(), plan])
        self.assertIn((replica.VOTERS, chosen), list(run.deployments(run.selected("voters", None))))
        changes = [s for s in plan.steps if "voter.maintenance_queue" in s.rules]
        self.assertEqual([s.request[s.command] for s in changes], [True, True, False, False])
        self.assertEqual([s.fresh_client for s in changes], [False, False, True, False])
        self.assertTrue(all(s.via == "left" and not s.pending for s in changes))
        altered = tuple(replace(s, fresh_client=False) for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "three-voter"):
            contract.validate([replace(plan, steps=altered)], contract.rulebook())

    def test_maintenance_never_accepts_early_release_or_partial_state(self):
        observations = [s for s in voters.maintenance().steps if "voter.maintenance_state" in s.rules]
        env = voters.bindings(ADDRESSES, dict(zip(voters.ROLES, range(3))))

        def reply(state):
            members = [{"name": name} for name in ADDRESSES]
            members[1].update({"self": True, "state": state, "stateStr": "RECOVERING" if state == 3 else "SECONDARY"})
            return {"ok": 1, "myState": state, "members": members, "set": replica.SET_NAME}

        self.assertEqual([bool(s.pending) for s in observations], [True, False, False, True])
        for step, state in zip(observations, [3, 3, 3, 2], strict=True):
            check(step.expect, reply(state), env)
            with self.assertRaises(Violation):
                check(step.expect, reply(5 - state), env)
            if step.pending:
                check(step.pending, reply(5 - state), env)
                with self.assertRaises(Violation):
                    check(step.pending, {**reply(state), "myState": 5 - state}, env)

    def test_maintenance_protects_data_and_continues_replication(self):
        plan = voters.maintenance()
        denied = [s for s in plan.steps if "voter.maintenance_read" in s.rules]
        self.assertEqual(len(denied), 3)
        for step in denied:
            self.assertEqual(step.request, plan.steps[1].request)
            check(step.expect, {"ok": 0}, {})
            for result in ({"ok": 1}, {"ok": 0, "cursor": {}}):
                with self.assertRaises(Violation):
                    check(step.expect, result, {})
        write, restored = [s for s in plan.steps if "voter.maintenance_sync" in s.rules]
        self.assertEqual(write.request["writeConcern"]["w"], 3)
        with self.assertRaises(Violation):
            check(write.expect, {"ok": 1, "n": 1, "writeConcernError": {"code": 64}}, {})
        cursor = {"id": Long(0), "ns": "voting.service_pause", "firstBatch": plan.steps[0].request["documents"]}
        check(restored.pending, {"ok": 1, "cursor": cursor}, {})
        with self.assertRaises(Violation):
            check(restored.expect, {"ok": 1, "cursor": cursor}, {})
        cursor["firstBatch"] = cursor["firstBatch"] + write.request["documents"]
        check(restored.expect, {"ok": 1, "cursor": cursor}, {})

    def test_sync_source_id_follows_the_configured_endpoint_across_elections(self):
        self.assertTrue(fields.compatible("string", voters.MEMBERS["primary"]))
        self.assertFalse(fields.compatible("string", voters.MEMBER_IDS["primary"]))
        self.assertFalse(fields.compatible("string", replace(voters.MEMBERS["left"], name="other")))
        plan = voters.sync_primary()
        self.assertIn((replica.VOTERS, [voters.bootstrap(), plan]),
                      list(run.deployments(run.selected("voters", None))))
        wrong_db, self_request, selection = [s for s in plan.steps if s.command == "replSetSyncFrom"]
        for wrong in (wrong_db, self_request):
            with self.assertRaises(Violation):
                check(wrong.expect, {"ok": 1}, {})
        for winner in range(3):
            roles = voters.assignment([hello(i, winner) for i in range(3)])
            env = voters.bindings(ADDRESSES, roles)
            self.assertEqual(resolve(selection.request, env),
                             {"replSetSyncFrom": ADDRESSES[winner], "$db": "admin"})
            self.assertEqual(resolve(self_request.request, env)["replSetSyncFrom"], env["left"])
            view = voters.source_status("left", "primary")
            members = [{"name": name} for name in ADDRESSES]
            source = {"syncSourceHost": ADDRESSES[winner], "syncSourceId": winner}
            own = members[roles["left"]]
            own.update({"_id": roles["left"], "self": True, "state": 2, "stateStr": "SECONDARY", **source})
            status = {"set": replica.SET_NAME, "myState": 2, "ok": 1, "members": members, **source}
            check(view, status, env)
            with self.assertRaises(Violation):
                check(view, {**status, "syncSourceId": roles["right"]}, env)
            own["syncSourceHost"] = env["right"]
            with self.assertRaises(Violation):
                check(view, status, env)

    def test_sync_selection_never_retries_mutations_or_finishes_without_a_source(self):
        plan = voters.sync_primary()
        polls = [s for s in plan.steps if "voter.sync_status" in s.rules]
        self.assertEqual([s.via for s in polls], ["primary", "left", "left", "primary"])
        self.assertEqual([bool(s.pending) for s in polls], [False, True, True, False])
        self.assertTrue(all(not s.pending for s in plan.steps if s.command == "replSetSyncFrom"))
        self.assertEqual(polls[1], polls[2])
        self.assertEqual(polls[1].pending.choices,
                         (voters.source_status("left", "right"), voters.source_status("left", None)))
        self.assertNotIn(polls[1].expect, polls[1].pending.choices)

    def test_oplog_fetch_can_trigger_reselection_but_never_changes_the_required_source(self):
        env = voters.bindings(ADDRESSES, {"primary": 0, "left": 1, "right": 2})
        poll = voters.sync_primary().steps[-2]

        def status(i):
            source = {"syncSourceId": i, "syncSourceHost": ADDRESSES[i] if i >= 0 else ""}
            members = [{"name": name} for name in ADDRESSES]
            members[1].update({"_id": 1, "self": True, "state": 2, "stateStr": "SECONDARY", **source})
            return {"set": replica.SET_NAME, "myState": 2, "ok": 1, "members": members, **source}

        with patch("wire.observe", side_effect=[status(-1), status(2), status(0)]) as read, patch("wire.time.sleep"):
            wire.exchange(None, 12, poll, env)
            self.assertEqual(read.call_count, 3)
            self.assertTrue(all(call.args[2].command == "replSetGetStatus" for call in read.call_args_list))
        for i, label in ((2, "other secondary"), (-1, "none")):
            with (patch("wire.observe", side_effect=[status(-1), status(i)]),
                  patch("wire.time.sleep"), patch("wire.time.monotonic", side_effect=[0, 5, 31])):
                with self.assertRaisesRegex(wire.SyncSourceTimeout, "sync source") as result:
                    wire.exchange(None, 12, poll, env)
                self.assertEqual(result.exception.window, {"elapsedMS": 31000, "polls": 2, "last": label})
        for bad in (status(1), {**status(2), "syncSourceId": 0}, {**status(0), "myState": 1}):
            with patch("wire.observe", return_value=bad) as read, self.assertRaises(Violation):
                wire.exchange(None, 12, poll, env)
            read.assert_called_once()

    def test_idle_abort_never_credits_a_real_catchup(self):
        plan = voters.abort_idle()
        self.assertEqual([s.via for s in plan.steps[::2]], list(voters.ROLES))
        for step in plan.steps[::2]:
            self.assertEqual(step.command, "replSetAbortPrimaryCatchUp")
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
