from dataclasses import replace
import unittest

import contract
from mongo80 import namespace_errors as n
from mongo80.terms import Violation, check


class NamespaceErrors(unittest.TestCase):
    def test_each_form_retains_the_prefix_collection(self):
        plans = list(n.histories(driver=False))
        initial = [p for p in plans if p.steps[1].rules[-1] in (n.READ, n.WRITE, n.PLAN)]
        self.assertEqual(len(initial), 16)
        for p in initial:
            self.assertEqual(len(p.steps), 7)
            for step, read in zip(p.steps[1::2], p.steps[2::2], strict=True):
                self.assertEqual(read.request["find"], "a")
                self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "a": 1}])
                for allowed in (73, 26):
                    check(step.expect, {"ok": 0, "code": allowed, "errmsg": "bad namespace"}, {})
                for bad in ({"ok": 1}, {"ok": 0, "code": 9, "errmsg": "bad command"},
                            {"ok": 0, "code": 73, "errmsg": "bad collection", "cursor": {}}):
                    with self.assertRaises(Violation):
                        check(step.expect, bad, {})

    def test_qualified_names_use_the_database_with_the_checked_rows(self):
        plans = list(n.extended(False))
        self.assertEqual(len(plans), 28)
        for plan in plans:
            db = plan.steps[0].request["$db"]
            self.assertEqual(len(plan.steps), 5 if plan.name.endswith("_filemd5") else 7)
            for step, read in zip(plan.steps[1::2], plan.steps[2::2], strict=True):
                self.assertEqual(read.request["$db"], db)
                if n.ROOT in step.rules:
                    self.assertEqual(step.expect.fields["code"], 73)
                    self.assertIn("\0", step.request["root"])
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 0, "code": 26, "errmsg": "missing"}, {})
                if n.ADMIN in step.rules:
                    self.assertEqual(step.request["$db"], "admin")
                    self.assertTrue(step.request[step.command].startswith(db + "."))
                    if step.command == "renameCollection":
                        self.assertTrue(step.request["to"].startswith(db + "."))

    def test_router_scope_and_operand_forms(self):
        plans = list(n.routers(driver=False))
        self.assertEqual(len(plans), 46)
        self.assertEqual({p.profile for p in plans}, {"router"})
        self.assertFalse(any(s.command in n.LOCAL_ONLY for p in plans for s in p.steps))
        routed = {p.steps[1].command: p for p in plans if n.ROUTED in p.steps[1].rules}
        self.assertEqual(set(routed), {"enableSharding", "mergeChunks", "shardCollection", "split",
                                       "moveChunk", "movePrimary", "updateZoneKeyRange"})
        for command, plan in routed.items():
            prefix = plan.steps[0].request["$db"] + "." if command in (
                "mergeChunks", "shardCollection", "split") else ""
            for name, step in zip(n.NAMES, plan.steps[1::2], strict=True):
                self.assertEqual(step.request["$db"], "admin")
                self.assertEqual(step.request[command], prefix + name)
        with self.assertRaisesRegex(ValueError, "invalid namespace rejection"):
            contract.validate([replace(plans[0], profile="standalone")], contract.rulebook(), "wire")

    def test_server_and_driver_codes_must_match(self):
        p = next(p for p in n.selected(True) if p.name.endswith("_insert"))
        for name, call in zip(n.NAMES, p.steps[1::2], strict=True):
            body = call.request["command"]
            self.assertEqual(body["insert"], name)
            started = {"name": "insert", "database": call.request["database"], "command": body}
            reply = {"ok": 0.0, "code": 73, "errmsg": "invalid"}
            error = {"domain": "server", "code": 73, "message": "invalid"}
            result = {"success": False, "events": [started], "reply": reply, "error": error}
            check(call.expect, result, {})
            with self.assertRaises(Violation):
                check(call.expect, {**result, "error": {**error, "code": 26}}, {})
        with self.assertRaisesRegex(ValueError, "invalid namespace rejection"):
            contract.validate([replace(p, steps=p.steps[:-1])], contract.rulebook(), "client")
