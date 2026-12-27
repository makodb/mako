"""Timeout spellings, transaction conflicts and cluster-wide lock state."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import ledger
import option_evidence
import run
from mongo80 import backup_barriers as backup, owners, prepared, replica
from mongo80.terms import Binary, Long, Unsupported, Violation, check, same_pattern


def tagged(p, rule):
    return [s for s in p.steps if rule in s.rules]


class BackupBarrierTests(unittest.TestCase):
    def test_binary_substitution_is_last_on_each_private_process(self):
        plans = [backup.option_control(path) for path in backup.TYPED]
        _, manual = ledger.options(plans)
        meta = option_evidence.planned({c: manual[c] for c in ("currentOp", "fsync")}, plans)
        self.assertEqual(meta["totals"]["typePair"]["planned"], len(backup.TYPED))
        clients = {p.name: p for p in backup.clients()}
        for path, plan in zip(backup.TYPED, plans, strict=True):
            bad = plan.steps[-1]
            self.assertEqual(bad.invalid_type, path)
            self.assertEqual(bad.request[path], Binary(b"wrong"))
            client = clients["driver-" + plan.name]
            self.assertFalse(client.steps[-1].expect.fields["success"])
            self.assertEqual(client.steps[-1].request["command"][path], bad.request[path])
            self.assertFalse(run.independent_tail(plan, len(plan.steps) - 1))
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 0, "errmsg": "no integer code"}, {})
            if path in (backup.FIELD, "lock"):
                self.assertEqual([s.command for s in plan.steps],
                                 ["currentOp", "fsync", "currentOp", "fsyncUnlock", "currentOp", "fsync"])
                self.assertEqual(plan.steps[0], plan.steps[-2])
                self.assertTrue(plan.steps[2].expect.fields["fsyncLock"])

    def test_enabled_controls_use_the_submitted_value_in_both_events(self):
        clients = {p.name: p for p in backup.clients()}
        controls = [(backup.option_control(k), "driver-locks_option_" + k.removeprefix("$")) for k in backup.TYPED]
        controls.extend((backup.invalid_case(k), "driver-locks_" + backup.name(k, False)) for k in backup.PROBES)
        for raw, name in controls:
            trial = raw.steps[-1]
            c = clients[name].steps[-1]
            success = c.review.expect
            self.assertTrue(run.terminal_review(raw, len(raw.steps)))
            self.assertTrue(run.terminal_review(clients[name], len(clients[name].steps)))
            self.assertTrue(same_pattern(trial.review.expect, success.fields["reply"]))
            self.assertTrue(same_pattern(c.expect.fields["events"], success.fields["events"]))
            self.assertEqual(c.request["command"], {k: v for k, v in trial.request.items() if k != "$db"})
            self.assertTrue(success.fields["success"])
            self.assertIn("error", success.absent)
            if trial.command == "fsync":
                body = {"ok": 1, "lockCount": Long(1)}
                bad = dict(body, lockCount=Long(2))
            else:
                rows = [{"op": "command"}]
                all_ops = "$all" in trial.request
                body = {"ok": 1, "inprog": rows if all_ops else []}
                bad = dict(body, inprog=[] if all_ops else rows)
            check(trial.review.expect, body, {})
            with self.assertRaises(Violation):
                check(trial.expect, body, {})
            with self.assertRaises(Violation):
                check(trial.review.expect, bad, {})

    def test_syntax_request_runs_on_both_sides_of_each_decision(self):
        self.assertEqual(len({p.name for p in backup.conflicts()}), 9)
        initial = backup.deadline(backup.SYNTAX)
        limited = initial.steps[-1]
        self.assertIn("backup.syntax_wait", limited.rules)
        self.assertEqual(limited.request, {"fsync": 1, "lock": True, backup.SYNTAX: 250, "$db": "admin"})
        self.assertTrue(limited.on_member)
        for commit in False, True:
            plan = backup.contended(commit, backup.SYNTAX)
            retry, = tagged(plan, "backup.retry")
            self.assertTrue(same_pattern(limited.request, retry.request))
            self.assertEqual(len(tagged(plan, "backup.released")), 2)
            self.assertEqual(plan.steps[-2], replace(prepared.read(plan.name, commit), on_member=True))
        with self.assertRaises(Unsupported):
            backup.deadline("unknown")
        wrong = replace(initial, steps=(*initial.steps[:-1], backup.deadline().steps[-1]))
        with self.assertRaises(ValueError):
            run.backup_deadline(wrong, len(wrong.steps), None, 1, {})
        with (patch.object(run.wire, "connect"), patch.object(run.wire, "dispatch"),
              patch.object(run, "backup_worker_state", return_value="unconfirmed"),
              patch.object(run.select, "select", return_value=([], [], [])),
              patch.object(run.wire, "completion", return_value={"ok": 0}),
              patch.object(run.wire, "exchange") as aborted):
            with self.assertRaises(TimeoutError):
                run.backup_deadline(initial, len(initial.steps), None, 1, {})
            self.assertEqual(aborted.call_args.args[2].command, "abortTransaction")

    def test_default_acquisition_clock_has_three_distinct_inputs(self):
        cases = [p for p in backup.deadlines() if backup.BASELINE in p.steps[-1].rules]
        self.assertEqual(len(cases), 3)
        self.assertEqual(len({p.name for p in cases}), 3)
        for option, plan in zip((None, *backup.PROBES), cases, strict=True):
            request = {"fsync": 1, "lock": True, "$db": "admin"}
            if option is not None:
                request[option] = 90000
            self.assertEqual(plan.steps[-1].request, request)
            self.assertTrue(plan.steps[-1].on_member)
            self.assertEqual(plan.steps[-2].command, "prepareTransaction")
            altered = replace(plan.steps[-1], request={**request, "maxTimeMS": 90000})
            forged = replace(plan, steps=(*plan.steps[:-1], altered))
            with self.assertRaisesRegex(ValueError, "invalid terminal"):
                run.backup_deadline(forged, len(plan.steps), None, 1, {})
            with self.assertRaisesRegex(ValueError, "invalid transaction preparation"):
                contract.validate([forged], contract.rulebook())
        with self.assertRaises(Unsupported):
            backup.deadline(None)
        with self.assertRaises(Unsupported):
            backup.deadline("other", baseline=True)

    def test_timeout_needs_a_failure_after_waiting_and_before_release(self):
        p = backup.deadline(None, baseline=True)
        for ns, ready, expected in ((200_000_000, True, Violation), (89_998_999_999, True, Violation),
                                    (89_999_000_000, True, None), (90_100_000_000, True, None),
                                    (120_000_000_000, False, TimeoutError)):
            events = []
            with (patch.object(run.wire, "connect"), patch.object(run.wire, "dispatch"),
                  patch.object(run, "backup_worker_state", side_effect=lambda port: events.append("sample")),
                  patch.object(run.time, "monotonic_ns", side_effect=(45, ns + 45)),
                  patch.object(run.select, "select", return_value=([1] if ready else [], [], [])) as wait,
                  patch.object(run.wire, "completion", side_effect=lambda *a: events.append("reply") or {"ok": 0}),
                  patch.object(run.wire, "exchange", side_effect=lambda c, i, s, e: events.append(s.command))):
                if expected:
                    with self.assertRaises(expected):
                        run.backup_deadline(p, len(p.steps), None, 1, {})
                else:
                    run.backup_deadline(p, len(p.steps), None, 1, {})
            self.assertEqual(wait.call_args.args[-1], 120)
            self.assertEqual(events, ["reply", "abortTransaction"] if ready else ["sample", "abortTransaction", "reply"])

    def test_missed_deadline_is_sampled_once_without_guessing_from_the_socket(self):
        worker = {"desc": "fsyncLockWorker", "waitingForLock": True}
        for rows in ([], [worker], [worker, worker], [{"desc": "other", "waitingForLock": True}]):
            reply = {"ok": 1, "cursor": {"firstBatch": rows, "id": Long(0)}}
            with patch.object(run.wire, "connect"), patch.object(run.wire, "observe", return_value=reply) as command:
                text = run.backup_worker_state(1)
            self.assertEqual("still waiting" in text, rows == [worker])
            command.assert_called_once()
            self.assertTrue(same_pattern(command.call_args.args[2], backup.worker()))
        with patch.object(run.wire, "connect", side_effect=TimeoutError):
            self.assertIn("unconfirmed", run.backup_worker_state(1))

    def test_integer_request_and_type_control_on_each_path(self):
        clients = {p.name: p for p in backup.clients()}
        for option in backup.PROBES:
            for wide in False, True:
                p = backup.timed(option, wide)
                acquire, = [s for s in p.steps if s.command == "fsync"]
                self.assertEqual(set(acquire.request), {"fsync", "lock", "$db", option})
                self.assertIs(type(acquire.request[option]), Long if wide else int)
                self.assertEqual(acquire.request[option], 5000)
                self.assertEqual(len(tagged(p, "backup.blocked")), 1)
                rows = p.steps[-1].expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(rows, [{"_id": 1}, {"_id": 3}])
                client = clients["driver-" + p.name]
                sent = client.steps[0].expect.fields["events"][0]["command"]
                self.assertIs(type(sent.fields[option]), type(acquire.request[option]))
                self.assertEqual(client.steps[0].expect.fields["reply"], acquire.expect)
                self.assertEqual(len(client.steps), 2 if wide else 3)
                if not wide:
                    final = backup.invalid_case(option).steps[-1]
                    self.assertIs(type(final.request[option]), str)
                    self.assertEqual(client.steps[-1].expect.fields["reply"], final.expect)
                    self.assertIs(client.steps[-1].expect.fields["success"], False)
                    with self.assertRaises(Violation):
                        check(final.expect, {"ok": 1, "lockCount": Long(1)}, {})
        for bad in (("other", True), (backup.FIELD, 1)):
            with self.assertRaises(Unsupported):
                backup.acquire(*bad)

    def test_same_request_after_the_decision_and_no_implicit_abort(self):
        for commit in False, True:
            p = backup.contended(commit)
            self.assertEqual([s.command for s in p.steps if not s.on_member], ["create"])
            self.assertEqual(p.profile, replica.ROUTER)
            initial, = tagged(backup.deadline(), "backup.wait")
            queued, = tagged(p, "backup.queued")
            wait, = tagged(p, "backup.worker")
            self.assertEqual(queued.start_before, 3)
            self.assertEqual(p.steps[p.steps.index(queued) - queued.start_before], wait)
            self.assertEqual(wait.pending.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(wait.expect.fields["cursor"].fields["firstBatch"],
                             [{"desc": "fsyncLockWorker", "waitingForLock": True}])
            retry, = tagged(p, "backup.retry")
            self.assertTrue(same_pattern(initial.request, retry.request))
            self.assertIn(backup.FIELD, retry.request)
            self.assertNotIn("maxTimeMS", retry.request)
            setup, proof = tagged(p, prepared.AUTHORITY)
            self.assertLess(p.steps.index(setup), p.steps.index(wait))
            self.assertLess(p.steps.index(wait), p.steps.index(proof))
            self.assertEqual(proof.expect.fields["prepareTimestamp"], prepared.TS)
            self.assertEqual(p.steps[p.steps.index(proof) + 1].command,
                             "commitTransaction" if commit else "abortTransaction")
            decision = p.steps[p.steps.index(proof) + 1]
            self.assertEqual(decision.request["writeConcern"], {"w": 1})
            check(initial.expect, {"ok": 0, "errmsg": "lock conflict"}, {})
            check(retry.expect, {"ok": 1, "lockCount": Long(1)}, {})
            for wrong in ({"ok": 1, "lockCount": Long(2)}, {"ok": 1}, {"ok": 0}):
                with self.assertRaises(Violation):
                    check(retry.expect, wrong, {})
            after = p.steps[-2].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(after, [prepared.DOC] if commit else [])
            bad = replace(retry, request={**retry.request, backup.FIELD: Long(250)})
            changed = replace(p, steps=tuple(bad if s is retry else s for s in p.steps))
            with self.assertRaisesRegex(ValueError, "transaction preparation"):
                contract.validate([changed], contract.rulebook())

    def test_only_a_timely_server_rejection_counts(self):
        p = backup.deadline()
        self.assertIn("backup.wait", p.steps[-1].rules)
        valid = {"ok": 0, "errmsg": "lock conflict"}
        locked = {"ok": 1, "lockCount": Long(1)}
        for ready, result, expected in ((True, valid, None), (False, valid, TimeoutError),
                                        (False, locked, TimeoutError), (True, locked, Violation)):
            events = []
            with (patch.object(run.wire, "connect"), patch.object(run.wire, "dispatch"),
                  patch.object(run, "backup_worker_state", return_value="unconfirmed"),
                  patch.object(run.select, "select", return_value=([1] if ready else [], [], [])),
                  patch.object(run.wire, "completion", side_effect=lambda *a: events.append("reply") or result),
                  patch.object(run.wire, "exchange", side_effect=lambda c, i, s, e: events.append(s.command))):
                if expected is not None:
                    with self.assertRaises(expected):
                        run.backup_deadline(p, len(p.steps), None, 1, {})
                else:
                    run.backup_deadline(p, len(p.steps), None, 1, {})
            order = ["reply", "abortTransaction"] if ready else ["abortTransaction", "reply"]
            self.assertEqual(events, order + (["fsyncUnlock"] if result is locked else []))
        with self.assertRaises(ValueError):
            run.backup_deadline(p, len(p.steps) - 1, None, 1, {})

    def test_cluster_counts_bind_each_owner_and_each_depth(self):
        p = backup.distributed(counts=True)
        env = {replica.MEMBER.name: "localhost:1", owners.HOST.name: "localhost:2"}
        for s, depth in zip(tagged(p, "backup.shard_counts"), [1, 2, 1, 0], strict=True):
            left, right = "config/localhost:1", "east/localhost:2"
            value = {"ok": 1, "lockCount": Long(depth)}

            def reply(raw, acquire):
                return {"ok": 1, "all": {"raw": raw}} if acquire else {"ok": 1, "raw": raw}

            acquire = s.command == "fsync"
            check(s.expect, reply({right: value, left: value}, acquire), env)
            with self.assertRaises(Violation):
                check(s.expect, reply({right: value, left: value}, not acquire), env)
            for raw in ({left: value}, {left: value, right: {**value, "lockCount": Long(depth + 1)}},
                        {left: value, "other/localhost:1": value}, {left: value, right: {"ok": 0}}):
                with self.assertRaises(Violation):
                    check(s.expect, reply(raw, acquire), env)
        self.assertEqual(len(tagged(p, "backup.member")), 8)
        for n, step in enumerate(p.steps, 1):
            self.assertEqual(run.independent_tail(p, n), "backup.shard_counts" in step.rules)
            if "backup.shard_counts" in step.rules:
                self.assertFalse(run.independent_tail(replace(p, steps=p.steps[:-1]), n))
            if "backup.member" in step.rules:
                self.assertEqual(step.request["ns"], "absent.unused")
                self.assertEqual(step.expect.fields["inprog"], [])

    def test_router_barrier_targets_both_ranges_and_recovers_the_same_keys(self):
        p = backup.distributed(counts=False)
        left, right = [s.request["documents"][0]["_id"] for s in tagged(p, "backup.blocked")]
        self.assertLess(left, 0)
        self.assertTrue(0 <= right < 20)
        for s in tagged(p, "backup.blocked"):
            self.assertEqual(s.request["maxTimeMS"], 100)
        control = tagged(p, "backup.member")
        self.assertEqual([type(s) is owners.DataStep for s in control], [False, True] * 3)
        self.assertEqual([s.on_member for s in control], [True, False] * 3)
        for i, key in enumerate((left, right)):
            batches = [s.expect.fields["cursor"].fields["firstBatch"] for s in p.steps[-2:]]
            self.assertIn({"_id": key}, batches[i])
            self.assertNotIn({"_id": key}, batches[1 - i])

    def test_fresh_process_for_every_acquisition(self):
        plans = run.selected(backup.SUITE, None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 29)
        deadlines = {p.name for p in backup.deadlines()}
        separate = [g[-1].name for profile, g in groups if profile == replica.ROUTER and g[-1].name in deadlines]
        self.assertCountEqual(separate, deadlines)
        for profile, group in groups:
            if profile == "standalone":
                self.assertEqual(len(group), 1)
            else:
                self.assertEqual(len(group), 2)
                self.assertEqual(group[0].name, replica.SETUPS[profile])
