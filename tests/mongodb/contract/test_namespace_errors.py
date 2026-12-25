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
