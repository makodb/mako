from copy import deepcopy
import unittest

from mongo80 import trace_fields, trace_tree as model
from mongo80.terms import Unsupported, Violation, check
from test_trace_prose import span
import trace_match
import trace_target


class TreePolicy(unittest.TestCase):
    def setUp(self):
        self.op = span("a", **{"db.operation.name": "find"})
        self.op["name"] = trace_fields.LABEL
        self.cmd = span("b", self.op, **{"db.command.name": "find", "db.namespace": "traces"})
        self.cmd["name"] = "find"
        self.sample = {"commands": ["find"], "count": 0, "result": "ok", "spans": [self.cmd, self.op]}
        self.checks = list(model.assertions())

    def read(self):
        return trace_match.snapshot(self.sample, model.CLIENT, self.checks)

    def test_payload_must_be_on_command_only(self):
        default, disabled, enabled = [h.steps[0] for h in model.histories()]
        for step in (default, disabled):
            check(step.expect, self.read(), {})
        with self.assertRaises(Violation):
            check(enabled.expect, self.read(), {})
        self.cmd.update(payload=True, containsFind=True)
        check(enabled.expect, self.read(), {})
        self.op.update(payload=True)
        with self.assertRaises(Violation):
            check(enabled.expect, self.read(), {})

    def test_grandchild_counts_as_extra_and_extra_does_not_mask_bad_fields(self):
        self.sample["spans"].insert(0, span("f", self.cmd))
        self.assertEqual(self.read()["matches"], [False] * 10 + [True, True, True, False, False])
        self.cmd["db.namespace"] = "other"
        self.assertEqual(self.read()["matches"][-5:], [False, True, True, False, False])

    def test_duplicate_requires_two_distinct_children(self):
        self.assertFalse(self.read()["matches"][-1])
        self.sample["spans"].append(dict(self.cmd, id="f" * 16))
        self.assertTrue(self.read()["matches"][-1])
        self.assertFalse(self.read()["matches"][0])

    def test_bad_parent_client_cycle_and_policy_rejected(self):
        for field, value in (("trace", "ce" * 16), ("parent", "f" * 16), ("parent", self.cmd["id"])):
            was = self.cmd[field]
            self.cmd[field] = value
            with self.assertRaises(Unsupported):
                self.read()
            self.cmd[field] = was
        for change in ({"client": "other"}, {"ignoreExtraSpans": 1}):
            with self.assertRaises(Unsupported):
                trace_match.snapshot(self.sample, model.CLIENT, [{**self.checks[0], **change}])
        request = deepcopy(next(model.histories()).steps[0].request)
        request["checks"][0]["ignoreExtraSpans"] = True
        with self.assertRaises(ValueError):
            trace_target.observe(1234, request, object())
