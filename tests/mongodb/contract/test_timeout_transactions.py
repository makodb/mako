import unittest

import contract
from mongo80 import timeout_transactions as model
from mongo80.terms import Violation, check
import run
import review_ledger
import timeout_transaction_target as target
import wire


class TransactionDeadlineTests(unittest.TestCase):
    def test_both_sources_require_matching_helper_authority(self):
        rules = contract.rulebook()
        review_ledger.audit(rules)
        for key in (model.END, model.IGNORE):
            changed = {**rules, key: dict(rules[key], witness="server-faults")}
            with self.assertRaisesRegex(ValueError, "unbound published comparison"):
                review_ledger.audit(changed)

    def test_session_end_sources(self):
        for plan in model.histories():
            step, = plan.steps
            if step.rules == (model.ABORT,):
                continue
            self.assertTrue(run.terminal_review(plan, 1))
            self.assertTrue(contract.independent_review(step))
            data = {"enabled": True, "disabled": True, "faults": 1, "abortStarted": True,
                    "events": [model.STARTED, model.FAILED], "elapsedUS": 150000, "result": "timeout"}
            check(step.expect, data, {})
            self.assertFalse(wire.comparison(step.review, data))
            with self.assertRaises(Violation):
                check(step.expect, dict(data, elapsedUS=150001), {})
            data["result"] = "success"
            self.assertTrue(wire.comparison(step.review, data))
            with self.assertRaises(Violation):
                check(step.expect, data, {})
            sample = [{"history": plan.name, "sample": data}]
            comparisons = [{"history": plan.name, "matched": True}]
            target.summarize(sample, [plan], [], comparisons)
            with self.assertRaises(ValueError):
                target.summarize(sample, [plan], [(plan.name, 1, step)], comparisons)
            with self.assertRaises(ValueError):
                target.summarize(sample, [plan], [], [])
            with self.assertRaises(ValueError):
                target.summarize([], [plan], [], comparisons)
            data["events"] = []
            with self.assertRaises(ValueError):
                target.summarize(sample, [plan], [], comparisons)

    def test_callback_deadline(self):
        plan = model.history(False, "callback")
        step, = plan.steps
        sample = {**step.expect, "elapsedUS": 310000}
        check(step.expect, sample, {})
        events = sample["events"]
        for change in ({"faults": 1}, {"events": events[:2]}, {"events": [*events, "insert.started"]},
                       {"result": "success"}):
            with self.assertRaises(Violation):
                check(step.expect, {**sample, **change}, {})

    def test_deployments(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 14)
        for profile in {p.profile for p in plans}:
            steps = [p.steps[0] for p in plans if p.profile == profile]
            self.assertEqual([s.request["mode"] for s in steps if s.request.get("observer") == "node"],
                             ["client", "session", "operation", "callback"])
        self.assertEqual(len({p.profile for p in plans}), 2)
        for p in plans:
            step, = p.steps
            req = step.request
            self.assertEqual(req["timeoutMS"], 150)
            self.assertEqual(req["install"]["data"]["blockTimeMS"], 200)
            self.assertEqual(req["install"]["mode"]["times"], 2 if step.rules == (model.ABORT,) else 1)
            with self.assertRaises(ValueError):
                target.observe((27017,), {**req, "timeoutMS": 151})
