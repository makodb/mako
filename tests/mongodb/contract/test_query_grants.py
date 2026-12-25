"""Two public access rules must be tested on a single complete C reply."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import query_grants as q
from mongo80.terms import Long, Violation, check
import run


def result(step, success=True):
    event = {"command": step.request["command"], "name": "aggregate", "database": "admin"}
    if success:
        cursor = {"id": Long(0), "ns": "admin.$cmd.aggregate", "firstBatch": []}
        return {"success": True, "events": [event], "reply": {"ok": 1.0, "cursor": cursor}}
    return {"success": False, "events": [event], "error": "denied",
            "reply": {"ok": 0.0, "code": 13, "errmsg": "denied"}}


class QueryGrantTests(unittest.TestCase):
    def test_isolated_decisions_and_roles(self):
        histories = q.histories()
        self.assertEqual(len({p.name for p in histories}), 10)
        self.assertEqual(list(run.deployments(histories)), [("secure", [p]) for p in histories])
        for name, actions in q.ROLES.items():
            for enabled in (True, False):
                h = q.program(name, enabled)
                for s in h.steps:
                    if s.command == "createUser":
                        self.assertEqual(s.expect.fields["events"][0]["command"], {})
                grants = [s.request["command"]["privileges"] for s in h.steps if s.command == "createRole"]
                if name in ("empty", "monitor"):
                    self.assertFalse(grants)
                else:
                    self.assertEqual(grants, [[{"resource": {"cluster": True}, "actions": list(actions)}]])
                identity, read = h.steps[-2:]
                self.assertEqual(identity.command, "connectionStatus")
                self.assertTrue(identity.request["command"]["showPrivileges"])
                permission = read.request["command"]["pipeline"][0]["$queryStats"]
                self.assertEqual("transformIdentifiers" in permission, enabled)
                allowed = name in ("monitor", "both") or name == "plain" and not enabled
                check(read.expect, result(read, allowed), {})
                with self.assertRaises(Violation):
                    check(read.expect, result(read, not allowed), {})

    def test_limited_identity_has_only_the_declared_grants(self):
        h = q.program("transformed", True)
        expected = h.steps[-2].expect.fields["reply"].fields["authInfo"].fields["authenticatedUserPrivileges"]
        row = {"resource": {"cluster": True}, "actions": [q.MASK]}
        check(expected, [row], {})
        for extra in ([], [row, row], [{**row, "actions": [q.READ, q.MASK]}], [{**row, "actions": [q.READ]}]):
            with self.assertRaises(Violation):
                check(expected, extra, {})

    def test_same_result_comparison(self):
        for enabled in (True, False):
            h = q.program("transformed", enabled)
            step = h.steps[-1]
            self.assertIn(q.STAGE, step.rules)
            self.assertEqual(step.review.rule, q.ACTION)
            self.assertEqual(step.review.expect.fields["events"], step.expect.fields["events"])
            i = len(h.steps)
            for successful in (False, True):
                actual = result(step, successful)
                report = {"failures": [], "sourceReviews": []}
                try:
                    run.check_public_result(h, i, step, actual, {}, report, set())
                except Violation as error:
                    with patch("builtins.print"):
                        run.failed_call("mongodb", h, i, step, actual, report, error)
                self.assertEqual(len(report["failures"]), int(successful))
                self.assertEqual(report["sourceReviews"], [{"history": h.name, "step": i, "rule": q.ACTION,
                                                             "matched": successful}])
            wrong = result(step)
            wrong["reply"]["cursor"]["firstBatch"] = [{"key": {}}]
            for pattern in (step.expect, step.review.expect):
                with self.assertRaises(Violation):
                    check(pattern, wrong, {})
            denied = result(step, False)
            denied["reply"]["cursor"] = {}
            with self.assertRaises(Violation):
                check(step.expect, denied, {})

    def test_preserve_requests_and_provenance(self):
        h = q.program("transformed", False)
        broken = replace(h, steps=(*h.steps[:-1], q.program("monitor", True).steps[-1]))
        with self.assertRaisesRegex(ValueError, "unregistered statistics privilege"):
            contract.validate([broken], contract.rulebook(), "client")
