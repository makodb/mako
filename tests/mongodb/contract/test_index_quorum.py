from dataclasses import replace
import socket
import unittest

import contract
import run
import voter_target
from mongo80 import index_quorum as q
from mongo80 import live_quorum, replica, voters
from mongo80.fields import compatible
from mongo80.terms import Long, Unsupported, Violation, check


class QuorumTests(unittest.TestCase):
    def test_entire_in_progress_build_can_change_its_threshold(self):
        build = q.Build(q.NAMES, 3)
        self.assertFalse(build.ready(2))
        successor, changed = build.change(q.NAMES[::-1], "majority")
        self.assertTrue(changed)
        self.assertTrue(successor.ready(2))
        self.assertFalse(successor.ready(1))
        single, changed = successor.change(q.NAMES, 1)
        self.assertTrue(changed)
        self.assertTrue(single.ready(1))
        self.assertFalse(build.ready(2))
        self.assertEqual([q.votes("majority", n) for n in range(1, 6)], [1, 2, 2, 3, 3])

    def test_invalid_membership_or_disabled_build_retains_original(self):
        build = q.Build(q.NAMES, 3)
        for names in ([], q.NAMES[:1], ["by_x"] * 2, ["by_x", "other"], [1, {}], "by_x"):
            self.assertEqual(build.change(names, 1), (build, False))
        self.assertEqual(build.change(q.NAMES, 0), (build, False))
        for value in (False, -1, 1.0, 4, "tenant"):
            with self.assertRaises(Unsupported):
                build.change(q.NAMES, value)
        for state in (q.Build(q.NAMES, 3, 0), q.Build(q.NAMES, 3, active=False)):
            self.assertEqual(state.change(q.NAMES, "majority"), (state, False))

    def test_separately_quoted_type_names_are_extracted_as_a_union(self):
        fields = contract.coverage(command=q.COMMAND)[q.COMMAND]["fields"]
        row, = [f for f in fields if f["path"] == "commitQuorum"]
        self.assertEqual(row["typeLabel"], "int or string")
        self.assertTrue(compatible(row["typeLabel"], 1))
        self.assertTrue(compatible(row["typeLabel"], "majority"))
        self.assertFalse(compatible(row["typeLabel"], True))

    def test_no_success_for_already_finished_group(self):
        attempts = [s for h in contract.compile_plans("index-quorum") for s in h.steps if s.command == q.COMMAND]
        self.assertEqual(len(attempts), 8)
        for step in attempts:
            if "api" in step.request:
                self.assertIs(step.expect.fields["success"], False)
                with self.assertRaises(Violation):
                    check(step.expect.fields["error"], {"code": 1, "domain": "other", "message": "io"}, {})
                response = step.expect.fields["reply"]
            else:
                response = step.expect
            with self.assertRaises(Violation):
                check(response, {"ok": 1}, {})
        calls = q.client().steps
        self.assertEqual([c.command for c in calls[-4:]], ["listIndexes", q.COMMAND, "listIndexes", "find"])

    def test_live_group_observed_before_requesting_full_change(self):
        deployments = list(run.deployments(run.selected("live-quorum", None)))
        for i, history in enumerate(live_quorum.histories()):
            self.assertEqual(deployments[i], (replica.VOTERS, [voters.bootstrap(), history]))
            delayed, = [s for s in history.steps if s.start_before]
            end = history.steps.index(delayed)
            observe, partial, hint, insert, change = history.steps[end - delayed.start_before:end]
            self.assertEqual(observe.member_event, "stop-left")
            self.assertEqual(delayed.request["commitQuorum"], q.DEFAULT)
            self.assertEqual(hint.request["hint"], q.NAMES[0])
            self.assertEqual(insert.request["writeConcern"]["w"], "majority")
            self.assertEqual(partial.request["indexNames"], list(q.NAMES[:1]))
            self.assertEqual(change.request["indexNames"], list(q.NAMES))
            with self.assertRaises(Violation):
                check(partial.expect, {"ok": 1}, {})
            check(change.expect, {"ok": 1}, {})
            for bad in (replace(delayed, start_before=1), replace(delayed, via="right")):
                steps = tuple(s if s is not delayed else bad for s in history.steps)
                with self.assertRaises(ValueError):
                    contract.validate([replace(history, steps=steps)], contract.rulebook())

    def test_active_catalog_and_commit_or_abort_are_distinct(self):
        success = {"ok": 1, "numIndexesBefore": 1, "numIndexesAfter": 3}
        failure = {"ok": 0, "code": 11000, "errmsg": "duplicate"}
        for conflict, history in enumerate(live_quorum.histories()):
            create, = [s for s in history.steps if s.start_before]
            before, after = [s for s in history.steps if s.command == "listIndexes"]
            ns = voters.DB + "." + create.request["createIndexes"]
            rows = [{"key": {"_id": 1}, "name": "_id_"}, *create.request["indexes"]]
            def reply(n):
                return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": rows[:n][::-1]}}
            check(before.pending, reply(1), {})
            check(before.expect, reply(3), {})
            check(after.expect, reply(1 if conflict else 3), {})
            check(create.expect, failure if conflict else success, {})
            for pattern in (before.pending, before.expect, after.expect):
                with self.assertRaises(Violation):
                    check(pattern, reply(2), {})
            with self.assertRaises(Violation):
                check(create.expect, success if conflict else failure, {})

    def test_early_completion_and_eof_before_quorum_change_fail(self):
        for closed in (True, False):
            client, server = socket.socketpair()
            with client, server:
                voter_target.require_pending({5: client})
                if closed:
                    server.close()
                else:
                    server.sendall(b"a")
                with self.assertRaises(Violation):
                    voter_target.require_pending({5: client})
