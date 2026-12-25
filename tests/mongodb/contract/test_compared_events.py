import unittest

import contract
from mongo80 import client, stable_client as stable
from mongo80.terms import Contains, IfPresent, Unsupported, Violation, check


def compared(other):
    command = {"find": "items"}
    expected = Contains({"events": [client.event(command)], "success": True}, ("error",))
    call = client.Call(("client.monitor",), "find", {}, expected)
    return client.ComparedCall.alongside(call, "client.other", Contains(other))


class ComparedEvents(unittest.TestCase):
    def test_injected_options_fail_independently(self):
        cmd = {"find": "items"}
        call = stable.annotate(compared({"events": [client.event(cmd)], "success": False}), None)
        for result, success in ((call.expect, True), (call.review.expect, False)):
            event = {"name": "find", "database": "contract", "command": cmd}
            check(result, {"events": [event], "success": success}, {})
            for field, value in (("apiVersion", "1"), ("apiStrict", False), ("apiDeprecationErrors", True)):
                changed = {**event, "command": {**cmd, field: value}}
                with self.assertRaises(Violation):
                    check(result, {"events": [changed], "success": success}, {})

    def test_separate_commands_and_explicit_false(self):
        extra = client.event({"getMore": 3, "collection": "items"})
        call = compared({"events": [client.event({"find": "items"}), IfPresent(extra)]})
        fixed = stable.annotate(call, {"version": "1", "strict": False})
        self.assertEqual(len(fixed.expect.fields["events"]), 1)
        first, optional = fixed.review.expect.fields["events"]
        self.assertEqual(first, fixed.expect.fields["events"][0])
        pattern = optional.pattern["command"]
        body = {"getMore": 3, "collection": "items", "apiVersion": "1", "apiStrict": False}
        check(pattern, body, {})
        for field in ("apiVersion", "apiStrict"):
            with self.assertRaises(Violation):
                check(pattern, {k: v for k, v in body.items() if k != field}, {})
        self.assertNotIn("apiVersion", extra["command"].fields)
        self.assertNotIn("apiStrict", call.expect.fields["events"][0]["command"].fields)

    def test_partial_comparisons_and_existing_omissions(self):
        for fields in ({"success": False}, {"events": []}):
            result = stable.annotate(compared(fields), None)
            self.assertEqual(result.review.expect.fields, fields)
        predeclared = client.event({"find": "items"}, stable.API_KEYS)
        call = compared({"events": [predeclared]})
        fixed = stable.annotate(call, None)
        self.assertEqual(fixed.review.expect.fields["events"], [predeclared])
        with self.assertRaises(Unsupported):
            stable.annotate(call, {"version": "1"})

    def test_ordinary_monitored_comparisons(self):
        checked = set()
        for plan in contract.compile_plans("all"):
            for step in plan.steps:
                if type(step) is not client.ComparedCall or "client.api_omitted" not in step.rules:
                    continue
                for item in step.review.expect.fields.get("events", []):
                    event = item.pattern if type(item) is IfPresent else item
                    cmd = event["command"]
                    self.assertTrue(set(stable.API_KEYS).isdisjoint(cmd.fields), plan.name)
                    self.assertTrue(set(stable.API_KEYS).issubset(cmd.absent), plan.name)
                    for field in stable.API_KEYS:
                        self.assertEqual(cmd.absent.count(field), 1, plan.name)
                    checked.add(step.review.rule)
        self.assertTrue({"client.grid_no_delete", "client.bits_decoded", "client.numeric_spelling"} <= checked)
