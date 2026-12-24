"""The binary controls never enable account output or supply a literal password."""

from dataclasses import replace
import unittest

import bsoncodec
import contract
import ledger
import option_evidence
import run
from mongo80 import account_option_pairs as cases, stable_client
from mongo80.terms import Binary, FreshPassword


class AccountOptions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_three_explicit_controls(self):
        _, manual = ledger.options(self.raw)
        result = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, self.raw)
        paths = {(r["command"], r["path"]) for r in result["options"] if "typePair" in r}
        self.assertEqual(paths, {("createUser", "pwd"), ("updateUser", "pwd"), ("usersInfo", "showCredentials")})
        for a, b in zip(self.raw, self.client, strict=True):
            for i, (s, call) in enumerate(zip(a.steps, b.steps, strict=True), 1):
                if s.invalid_type:
                    self.assertEqual(s.request[s.invalid_type], Binary(b"wrong"))
                    self.assertIn("users", s.expect.absent)
                    self.assertTrue(run.independent_tail(a, i))
                    self.assertTrue(run.independent_tail(b, i))
                    self.assertFalse(call.expect.fields["success"])
                if s.command in ("createUser", "updateUser"):
                    event, = call.expect.fields["events"]
                    self.assertEqual(event["command"], {})
                    self.assertIn("client.identity_redaction", call.rules)
                    if not s.invalid_type:
                        self.assertIs(type(s.request["pwd"]), FreshPassword)
                        sample = bsoncodec.prepare_request(call.request, generate=lambda _: "test")
                        self.assertEqual(sample["command"]["pwd"], "test")
                        self.assertIs(type(call.request["command"]["pwd"]), FreshPassword)

    def test_switch_only_on_empty_database(self):
        plan = self.raw[-1]
        self.assertEqual({s.command for s in plan.steps}, {"usersInfo"})
        self.assertEqual({s.request["usersInfo"] for s in plan.steps}, {1})
        self.assertEqual(len({s.request["$db"] for s in plan.steps}), 1)
        for step in plan.steps:
            if not step.invalid_type:
                self.assertIs(step.request.get("showCredentials", False), False)
                self.assertFalse(step.expect.fields["users"].members)
        self.assertEqual(len({h.steps[0].request["$db"] for h in self.raw}), 3)

    def test_exception_is_tied_to_entire_registered_history(self):
        rules = contract.rulebook()
        for layer, plans in (("wire", self.raw), ("client", self.client)):
            for plan in plans:
                steps = list(plan.steps)
                bad = steps[-4]
                self.assertTrue(cases.reviewed(plan, layer, bad.command))
                self.assertFalse(cases.reviewed(replace(plan, profile="secure"), layer, bad.command))
                body = bad.request if layer == "wire" else bad.request["command"]
                path, = cases.SCOPE[bad.command]
                for value in (True, "literal", Binary(b"changed")):
                    cmd = {**body, path: value}
                    request = cmd if layer == "wire" else {**bad.request, "command": cmd}
                    steps[-4] = replace(bad, request=request)
                    altered = replace(plan, steps=tuple(steps))
                    self.assertFalse(cases.reviewed(altered, layer, bad.command))
                    with self.assertRaisesRegex(ValueError, "public account"):
                        contract.validate([altered], rules, layer)
                with self.assertRaisesRegex(ValueError, "public account"):
                    contract.validate([replace(plan, steps=plan.steps[:-1])], rules, layer)
