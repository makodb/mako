import unittest

import contract
import driver_model
from mongo80 import client_commit as commit
from mongo80.terms import Binary, Long, Unsupported, Violation, check
import wire


ID = {"id": Binary(bytes.fromhex("00112233445546778899001122334455"), 4)}


class CommitPeerTests(unittest.TestCase):
    def test_only_ambiguous_commit_uses_the_same_number_and_majority(self):
        for case in commit.CASES:
            plan, script = case.compile()
            self.assertNotIn(plan, contract.compile_plans("all"))
            number, previous = 0, None
            turns = iter(script)
            for outcome in case.commits:
                if previous != "unknown":
                    number += 1
                    first, _ = next(turns)
                    self.assertEqual(first["name"], "insert")
                    self.assertEqual(first["command"].fields["documents"], [{"_id": number}])
                finish, reply = next(turns)
                self.assertEqual(finish["name"], "commitTransaction")
                fields = finish["command"].fields
                self.assertEqual(fields["txnNumber"], Long(number))
                self.assertEqual(fields["maxTimeMS"], Long(20000))
                self.assertEqual(fields["writeConcern"]["w"], "majority" if previous == "unknown" else 1)
                self.assertEqual(reply, commit.commit_reply(outcome))
                previous = outcome
            (close, _), = turns
            self.assertEqual(close["name"], "endSessions")
            callback, = (s for s in plan.steps if s.request["api"] == commit.API)
            self.assertEqual(callback.expect.fields["attempts"], number)
            self.assertEqual(callback.expect.fields["success"], previous == "ok")
            if previous in ("expired", "nested"):
                self.assertEqual(callback.expect.fields["reply"].fields["errorLabels"], [commit.UNCERTAIN])

    def test_nested_command_deadline_is_terminal_even_after_a_retry(self):
        for outcomes, attempts in ((("nested",), 1), (("unknown", "nested"), 1), (("transient", "nested"), 2)):
            plan, script = commit.Case(outcomes).compile()
            call, = (s for s in plan.steps if s.request["api"] == commit.API)
            self.assertIn("client.commit_nested", call.rules)
            self.assertFalse(call.expect.fields["success"])
            self.assertEqual(call.expect.fields["attempts"], attempts)
            self.assertEqual([s["name"] for s, _ in script[-2:]], ["commitTransaction", "endSessions"])
            self.assertEqual(sum(s["name"] == "commitTransaction" for s, _ in script), len(outcomes))
            reply = {**script[-2][1], "errorLabels": [commit.UNCERTAIN]}
            check(call.expect.fields["reply"], reply, {})
            check(call.expect.fields["error"], {"code": 50, "message": "expired"}, {})
            for bad in (script[-2][1], {**reply, "code": 50}, {**reply, "errorLabels": []},
                        {**reply, "writeConcernError": {"code": 64, "errmsg": "timeout"}},
                        {**commit.commit_reply("expired"), "errorLabels": [commit.UNCERTAIN]}):
                with self.assertRaises(Violation):
                    check(call.expect.fields["reply"], bad, {})
            with self.assertRaises(Unsupported):
                commit.Case(outcomes + ("ok",))

    def test_wire_identity_and_exact_sequence(self):
        case = commit.Case(("unknown", "ok"))
        _, script = case.compile()
        first, finish, retry, close = (e for e, _ in script)
        env = {}
        verify = driver_model.verify_transaction
        limits = case.hello()
        command = {**first["command"].fields, "lsid": ID, "$db": "contract"}
        with self.assertRaises(Violation):
            verify(wire.frame(1, {**command, "documents": [{"_id": 7}]}, "documents"), first, limits, env)
        self.assertFalse(env)
        verify(wire.frame(1, command, "documents"), first, limits, env)
        self.assertEqual(len(env), 1)
        command = {**finish["command"].fields, "lsid": ID, "$db": "admin"}
        verify(wire.frame(2, command), finish, limits, env)
        for patch in ({"lsid": {}}, {"txnNumber": Long(2)}, {"autocommit": True}, {"$db": "contract"}):
            with self.assertRaises(Violation):
                verify(wire.frame(2, {**command, **patch}), finish, limits, env)
        with self.assertRaises(Violation):
            verify(wire.frame(3, command), retry, limits, env)
        command["writeConcern"] = {"w": "majority", "wtimeout": Long(10000)}
        verify(wire.frame(3, command), retry, limits, env)
        for ids in ([], [ID, ID], [{"id": 0}]):
            with self.assertRaises(Violation):
                verify(wire.frame(4, {"endSessions": ids, "$db": "admin"}), close, limits, env)
        verify(wire.frame(4, {"endSessions": [ID], "$db": "admin"}), close, limits, env)

    def test_no_unspecified_retries(self):
        for outcomes in ((), ("unknown",), ("expired", "ok"), ("denied", "ok"), ("ok", "ok")):
            with self.assertRaises(Unsupported):
                commit.Case(outcomes)
