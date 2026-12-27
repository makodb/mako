from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, replica, routed_txn, routing, shard_transactions as model
from mongo80.terms import Bind, Kind, Long, Ref, Unsupported, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ShardTransactions(unittest.TestCase):
    def test_owner_and_session_boundaries(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans[0], owners.bootstrap())
        self.assertEqual(len(plans), 21)
        self.assertEqual(list(run.deployments(plans)), [(replica.SHARDS, plans)])
        for plan in plans[1:]:
            self.assertEqual(run.selected(model.SUITE, plan.name), [plans[0], plan])
        for commit in (True, False):
            for read in (True, False):
                plan = model.remote(commit, read)
                statements = [s for s in plan.steps if model.STATEMENT in s.rules]
                self.assertEqual(statements[0].command, "find" if read else "update")
                self.assertEqual(statements[0].request["readConcern"], {"level": "snapshot"})
                self.assertEqual(statements[-1].request["txnNumber"], Long(2))
                self.assertEqual([s.request.get("startTransaction") for s in statements],
                                 [True] + [None] * (len(statements) - 2) + [True])
                self.assertEqual(len({s.request["lsid"]["id"] for s in statements}), 1)
                terminals = [s for s in plan.steps if model.FINISH in s.rules]
                self.assertEqual([s.command for s in terminals],
                                 ["commitTransaction" if commit else "abortTransaction", "commitTransaction"])
                for call, previous in zip(terminals, statements[-2:], strict=True):
                    token = previous.expect.fields["recoveryToken"]
                    self.assertEqual(token.kind, Kind.DOCUMENT)
                    self.assertEqual(call.request["recoveryToken"], Ref(token.name, Kind.DOCUMENT))
                    self.assertEqual(call.request["writeConcern"], {"w": "majority"})
                    self.assertEqual(call.request["$db"], "admin")
                self.assertNotEqual(*(s.request["recoveryToken"] for s in terminals))

    def test_no_early_publication_or_residual_copy(self):
        before = [{"_id": 1, "balance": 10}]
        debited, credited = [{"_id": 1, "balance": 7}], [*before, {"_id": 2, "balance": 3}]
        for commit in (True, False):
            plan = model.remote(commit, False)
            private = [s for s in plan.steps if model.STATEMENT in s.rules and s.command == "find"]
            outside = [s for s in plan.steps if "owners.route" in s.rules]
            self.assertEqual([rows(s) for s in private], [debited, credited, credited if commit else before])
            self.assertEqual([rows(s) for s in outside[:4]], [before] * 4)
            with self.assertRaises(Violation):
                check(rows(outside[3]), credited, {})
            after = [debited, credited] if commit else [before] * 2
            self.assertEqual([rows(s) for s in outside[4:]], after)
            checks = [s for s in plan.steps if "owners.resident" in s.rules]
            self.assertEqual([rows(s) for s in checks if type(s) is owners.DataStep], [before, before, *after])
            self.assertEqual([rows(s) for s in checks if s.on_member], [[]] * 4)
            for s in checks:
                if s.on_member:
                    with self.assertRaises(Violation):
                        check(rows(s), before, {})

    def test_cross_shard_snapshot_precedes_the_first_read_of_the_second_member(self):
        ten = [{"_id": 1, "balance": 10}]
        changed = [{"_id": 1, "balance": 15}]
        for first in (routing.SHARD, owners.SHARD):
            for decision in ("read", "abort", "commit"):
                plan = model.shared(first, decision)
                reads = [s for s in plan.steps if model.SHARED in s.rules and s.command == "find"]
                self.assertEqual([s.request["find"] for s in reads], ["origin", "other"] * 2)
                self.assertEqual(reads[0].request["readConcern"], {"level": "snapshot"})
                self.assertTrue(reads[0].request["$db"].endswith("_" + first))
                self.assertNotEqual(reads[0].request["$db"], reads[1].request["$db"])
                other = [s for s in plan.steps if s.command == "update" and "lsid" not in s.request]
                self.assertEqual(len(other), 1)
                self.assertLess(plan.steps.index(reads[0]), plan.steps.index(other[0]))
                self.assertLess(plan.steps.index(other[0]), plan.steps.index(reads[1]))
                private = ten if decision == "read" else [{"_id": 1, "balance": 7}]
                self.assertEqual(list(map(rows, reads)), [ten, ten, private, ten])
                for step in reads[1::2]:
                    with self.assertRaises(Violation):
                        check(rows(step), changed, {})
                end, = [s for s in plan.steps if model.DECIDE in s.rules]
                self.assertEqual(end.command, "abortTransaction" if decision == "abort" else "commitTransaction")
                self.assertEqual(end.request["writeConcern"], {"w": "majority"})
                token = reads[-1].expect.fields["recoveryToken"]
                self.assertEqual(end.request["recoveryToken"], Ref(token.name, token.kind))
                outside = [rows(s) for s in plan.steps if "owners.route" in s.rules]
                expected = private if decision == "commit" else ten
                self.assertEqual(outside, [ten, ten, changed, ten, expected, changed])

    def test_each_participant_keeps_only_its_rows(self):
        plan = model.shared(routing.SHARD, "commit")
        after = [s for s in plan.steps if "owners.resident" in s.rules][-4:]
        self.assertEqual([rows(s) for s in after],
                         [[], [{"_id": 1, "balance": 7}], [{"_id": 1, "balance": 15}], []])
        with self.assertRaises(Violation):
            check(rows(after[2]), [{"_id": 1, "balance": 10}], {})
        with self.assertRaises(Unsupported):
            model.shared("unknown", "abort")
        with self.assertRaises(Unsupported):
            model.shared(owners.SHARD, "discard")

    def test_joint_decision_and_idempotence_for_each_writer_order(self):
        for first in (routing.SHARD, owners.SHARD):
            for commit in (False, True):
                plan = model.transfer(first, commit)
                private = [s for s in plan.steps if model.TRANSFER in s.rules]
                self.assertEqual([s.command for s in private], ["update", "update", "find", "find"])
                self.assertEqual(len({s.request["$db"] for s in private}), 2)
                self.assertTrue(private[0].request["$db"].endswith("_" + first))
                self.assertEqual([rows(s)[0]["balance"] for s in private[-2:]], [7, 13])
                end = [s for s in plan.steps if model.PUBLISH in s.rules]
                self.assertEqual(len(end), 2 if commit else 1)
                token = private[-1].expect.fields["recoveryToken"]
                for s in end:
                    self.assertEqual(s.request["recoveryToken"], Ref(token.name, token.kind))
                    self.assertEqual(s.request["lsid"], private[0].request["lsid"])
                    self.assertEqual(s.request["txnNumber"], Long(1))
                if commit:
                    self.assertIn(model.REPEAT, end[1].rules)
                    self.assertEqual(end[1].request, {**end[0].request, "writeConcern":
                                                     {"w": "majority", "wtimeout": 10000}})
                visible = [rows(s)[0]["balance"] for s in plan.steps if "owners.route" in s.rules]
                self.assertEqual(visible, [10] * 4 + ([7, 13] * 2 if commit else [10, 10]))

    def test_transfer_rejects_missing_or_repeated_side(self):
        plan = model.transfer(owners.SHARD, True)
        visible = [rows(s) for s in plan.steps if "owners.route" in s.rules][-2:]
        for balances in ((10, 13), (7, 10), (4, 16), (10, 10)):
            with self.assertRaises(Violation):
                check(visible, [[{"_id": 1, "balance": n}] for n in balances], {})
        with self.assertRaises(Unsupported):
            model.transfer(routing.SHARD, None)

    def test_recovery_carries_only_client_identity_and_the_latest_commit_token(self):
        plans = run.selected(model.RECOVERY, None)
        self.assertEqual(plans, [owners.bootstrap(), *model.recovery()])
        self.assertEqual(list(run.deployments(plans)),
                         [(replica.SHARDS, [plans[0], h]) for h in plans[1:]])
        for first in (routing.SHARD, owners.SHARD):
            for commit in (None, False, True):
                h = model.transfer(first, commit, restart=True)
                self.assertIn(h, plans)
                self.assertNotIn(h, contract.compile_plans("fast"))
                boundary, = [i for i, step in enumerate(h.steps) if step.reopen_before]
                flushes = h.steps[boundary - 2:boundary]
                self.assertEqual([s.command for s in flushes], ["fsync", "fsync"])
                self.assertIs(type(flushes[0]), owners.DataStep)
                self.assertTrue(flushes[1].on_member)
                expected = ("session1", "participantToken3") if commit else ("session1",)
                self.assertEqual(h.steps[boundary].preserve, expected)
                before = [s.command for s in h.steps[:boundary] if model.PUBLISH in s.rules]
                self.assertEqual(before, [] if commit is None else
                                 ["commitTransaction" if commit else "abortTransaction"])
                after = h.steps[boundary:]
                self.assertFalse(any(s.command in {"insert", "update", "addShard", "enableSharding",
                                                   "replSetInitiate", "startSession"} for s in after))
                retries = [s for s in after if model.RETRY in s.rules]
                self.assertEqual(len(retries), int(bool(commit)))
                reads = [s for s in after if model.RESTORE in s.rules]
                self.assertEqual(len(reads), 12 if commit else 6)
                self.assertEqual([rows(s)[0]["balance"] for s in reads if "owners.route" in s.rules],
                                 [7, 13] * 2 if commit else [10, 10])

    def test_recovery_refuses_rebinding_or_a_missing_participant_flush(self):
        h = model.transfer(owners.SHARD, True, restart=True)
        i, = [i for i, step in enumerate(h.steps) if step.reopen_before]
        steps = list(h.steps)
        for changed in (steps[:i-2] + steps[i-1:],
                        steps[:i] + [replace(steps[i], preserve=("session1",))] + steps[i+1:]):
            with self.assertRaises(ValueError):
                contract.validate([replace(h, steps=tuple(changed))], contract.rulebook())

    def test_public_transfer_binds_both_databases_and_the_last_token(self):
        for first in (routing.SHARD, owners.SHARD):
            for commit in (False, True):
                plan = model.client_transfer(first, commit)
                start, = [s for s in plan.steps if model.OPTIONS in s.rules]
                self.assertEqual(start.request["w"], "majority")
                self.assertEqual(start.request["level"], "snapshot")
                self.assertEqual(start.expect.fields["events"], [])
                a, b, c, d, outside_a, outside_b = [s for s in plan.steps if model.BODY in s.rules]
                self.assertEqual(a.request["collection"], b.request["collection"])
                self.assertNotEqual(a.request["database"], b.request["database"])
                self.assertTrue(a.request["database"].endswith("_" + first))
                for write in (a, b):
                    response = write.expect.fields["reply"].fields
                    self.assertEqual([response[k] for k in ("matchedCount", "modifiedCount")], [1, 1])
                self.assertEqual([s.expect.fields["rows"][0]["balance"] for s in (c, d)], [7, 13])
                self.assertEqual([s.expect.fields["rows"][0]["balance"] for s in (outside_a, outside_b)],
                                 [7, 13] if commit else [10, 10])
                saved = d.expect.fields["routerEvents"][1].fields["recoveryToken"]
                complete = [s for s in plan.steps if model.END in s.rules]
                self.assertEqual(len(complete), 2 if commit else 1)
                for i, s in enumerate(complete):
                    event, = s.expect.fields["events"]
                    self.assertEqual(event["database"], "admin")
                    fields = event["command"].fields
                    self.assertEqual(fields["recoveryToken"].name, saved.name)
                    self.assertEqual(fields["writeConcern"]["w"], "majority")
                    self.assertEqual(fields["txnNumber"], Long(1))
                    self.assertEqual("wtimeout" in fields["writeConcern"], bool(i))
                    self.assertEqual(s.expect.fields["routerEvents"][0]["server"], routed_txn.SERVER)
                    if commit:
                        self.assertIn(model.REFRESH, s.rules)
                        saved = s.expect.fields["routerEvents"][-1].fields["recoveryToken"]
                        self.assertEqual(saved.name, s.expect.fields["reply"].fields["recoveryToken"].name)

    def test_commit_token_replaces_the_statement_token_even_for_an_empty_document(self):
        calls = model.client_transfer(owners.SHARD, True).steps
        first, repeat = [step for step in calls if step.command == "commitTransaction"]
        capture = first.expect.fields["routerEvents"][-1].fields["recoveryToken"]
        event, = repeat.expect.fields["events"]
        sent = event["command"].fields["recoveryToken"]
        self.assertEqual(sent.name, capture.name)
        reply = first.expect.fields["reply"]
        for updated in ({}, {"token": 2}, {"member": {"name": "private"}}):
            state = {"transferToken4": {"token": 1}}
            check(capture, updated, state)
            check(reply, {"ok": 1, "recoveryToken": updated}, state)
            check(sent, updated, state)
            for wrong in (None, 7, {"token": 1}):
                with self.assertRaises(Violation):
                    check(reply, {"ok": 1, "recoveryToken": wrong}, state)
                with self.assertRaises(Violation):
                    check(sent, wrong, state)
        for invalid in (None, [], 123):
            with self.assertRaises(Violation):
                check(capture, invalid, {})

    def test_public_router_observations_and_terminal_database(self):
        for plan in contract.compile_plans(model.SUITE)[-2:]:
            db = plan.steps[0].request["command"]["enableSharding"]
            self.assertEqual(plan.steps[0].request["command"]["primaryShard"], owners.SHARD)
            self.assertEqual([s.command for s in plan.steps if model.DRIVER in s.rules],
                             ["create", "insert", "find", "find"])
            for step in plan.steps:
                if model.DRIVER in step.rules:
                    self.assertEqual(step.request["database"], db)
                    self.assertEqual(step.expect.fields["events"][0]["database"], db)
            write, read, end = [s for s in plan.steps if routed_txn.PIN in s.rules]
            self.assertIsInstance(write.expect.fields["routerEvents"][0]["server"], Bind)
            self.assertEqual(read.expect.fields["routerEvents"][0]["server"], routed_txn.SERVER)
            event, = end.expect.fields["events"]
            self.assertEqual(event["database"], "admin")
            self.assertEqual(event["command"].fields["recoveryToken"].name,
                             read.expect.fields["routerEvents"][1].fields["recoveryToken"].name)

    def test_wrong_profile_and_stale_token_are_rejected(self):
        plan = model.remote(True, True)
        rules = contract.rulebook()
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, profile=replica.ROUTER)], rules)
        steps = list(plan.steps)
        i = next(i for i, s in enumerate(steps) if model.FINISH in s.rules)
        steps[i] = replace(steps[i], request={**steps[i].request, "recoveryToken": Ref("participantToken0")})
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, steps=tuple(steps))], rules)
