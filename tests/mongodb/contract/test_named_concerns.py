"""A missing acknowledgment mode and an invalid command are different transitions."""

from dataclasses import replace
import unittest

import contract
from mongo80 import concern_options as wc, named_concerns as mode
from mongo80.terms import Unsupported, Violation, check, fail, same_pattern


class ReplicaModes(unittest.TestCase):
    def test_each_operation_checks_its_postcondition_after_both_acknowledgments(self):
        for action in wc.ACTIONS:
            with self.subTest(action=action):
                for missing, rule, setting in ((True, "mode.unknown", mode.MISSING),
                                               (False, "mode.majority", wc.MAJORITY)):
                    plan = mode.direct(action, missing)
                    original, index, _ = wc.fixture(action, plan.name.removeprefix("output_"), replica_set=True)
                    self.assertEqual(plan.profile, "replica")
                    self.assertTrue(same_pattern(plan.steps[:index], original.steps[:index]))
                    self.assertTrue(same_pattern(plan.steps[index + 1:], original.steps[index + 1:]))
                    self.assertIn("find", [s.command for s in plan.steps[index + 1:]])
                    before, sent = original.steps[index], plan.steps[index]
                    self.assertIn(rule, sent.rules)
                    self.assertEqual(sent.request, wc.add(before.request, setting))
                    self.assertEqual("writeConcernError" in sent.expect.fields, missing)
                    self.assertEqual("writeConcernError" in sent.expect.absent, not missing)
                    self.assertIn("writeErrors", sent.expect.absent)
                    self.assertEqual({k: v for k, v in sent.expect.fields.items() if k != "writeConcernError"},
                                     before.expect.fields)

    def test_missing_mode_is_not_a_parse_error_timeout_or_item_error(self):
        step = mode.direct("insert", True).steps[2]
        effective = {"w": "invalid", "provenance": "clientSupplied"}
        info = {"writeConcern": effective}
        error = {"code": 79, "codeName": "UnknownReplWriteConcern", "errmsg": "not configured", "errInfo": info}
        reply = {"ok": 1, "n": 1, "writeConcernError": error}
        check(step.expect, reply, {})
        for wrong in ({"n": 0}, {"ok": 0}, {"writeErrors": [error]}, {"writeConcernError": None}):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, **wrong}, {})
        for wrong in ({"code": 64}, {"codeName": "UnsatisfiableWriteConcern"}, {"errmsg": ""},
                      {"errInfo": dict(info, wtimeout=True)}, {"errInfo": {}},
                      {"errInfo": {"writeConcern": dict(effective, w="other")}},
                      {"errInfo": {"writeConcern": dict(effective, provenance="customDefault")}}):
            with self.assertRaises(Violation):
                check(step.expect, dict(reply, writeConcernError={**error, **wrong}), {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 0, **error}, {})
        with self.assertRaises(Unsupported):
            mode.unknown(fail(79), "missing")
        with self.assertRaises(Unsupported):
            mode.direct("applyOps", 1)

    def test_only_the_exact_replay_operation_is_admitted(self):
        for plan in mode.replays():
            step = plan.steps[-2]
            original, = step.request["applyOps"]
            self.assertEqual(original["op"], "u")
            self.assertEqual(original["o2"], {"_id": 1})
            self.assertEqual(original["ns"], "catalog_" + plan.name + ".items")
            different = replace(step, request={**step.request, "applyOps": [dict(original, o2={"_id": 2})]})
            with self.assertRaisesRegex(ValueError, "restricted administration"):
                contract.validate([replace(plan, steps=(*plan.steps[:-2], different, plan.steps[-1]))],
                                  contract.rulebook())
