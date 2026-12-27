import io
import unittest
from contextlib import contextmanager, redirect_stdout
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import Mock, patch

import contract
import driver
import reference_report
import run
from mongo80 import maintenance as m
from mongo80.terms import Violation, check


def result(step, busy=False):
    event = {"name": "autoCompact", "database": "admin", "command": step.request["command"]}
    if busy:
        return {"events": [event], "success": False, "reply": {"ok": 0, "code": 314, "errmsg": "busy"},
                "error": "busy"}
    return {"events": [event], "success": True, "reply": {"ok": 1}}


class CompactionApplication(unittest.TestCase):
    def setUp(self):
        self.plan = m.retrying()
        self.transitions = [(i, s) for i, s in enumerate(self.plan.steps, 1) if type(s) is m.Transition]

    def test_explicit_transition_repetition_is_bounded(self):
        self.assertEqual([i for i, _ in self.transitions], [8, 9])
        for _, step in self.transitions:
            for count in (0, 1, 10, 11):
                issue = Mock(side_effect=[result(step, True)] * count + [result(step)])
                attempts = {}
                with patch.object(driver.time, "sleep") as pause:
                    observed = driver.compaction_action(step, issue, attempts)
                self.assertEqual(issue.call_count, min(count + 1, 11))
                self.assertEqual(attempts, {"calls": issue.call_count})
                self.assertEqual(pause.call_count, min(count, 10))
                for args, _ in pause.call_args_list:
                    self.assertEqual(args, (0.001,))
                if count <= 10:
                    check(step.expect, observed, {})
                else:
                    with self.assertRaises(Violation):
                        check(step.expect, observed, {})

    def test_no_other_reply_or_extra_event_can_authorize_a_repeat(self):
        for _, step in self.transitions:
            busy = result(step, True)
            event, = busy["events"]
            for alternate in ({"events": []}, {"events": [event, event]}, {"success": True},
                              {"events": [dict(event, command=dict(event["command"], apiStrict=True))]},
                              {"error": ""}, {"reply": dict(busy["reply"], code=2)},
                              {"reply": {"ok": 0, "code": 314}}, {"reply": {"ok": 1}}):
                actual = {**busy, **alternate}
                issue = Mock(side_effect=[actual, result(step)])
                self.assertIs(driver.compaction_action(step, issue, {}), actual)
                issue.assert_called_once()
                with self.assertRaises(Violation):
                    check(step.expect, actual, {})
            ordinary = self.plan.steps[6]
            issue = Mock(return_value=result(ordinary, True))
            driver.compaction_action(ordinary, issue, {})
            issue.assert_called_once()

    def test_controlled_application_checks_each_refusal_before_retrying(self):
        for plan, count in zip(m.controlled(), (2, 10), strict=True):
            i, = [i for i, s in enumerate(plan.steps) if m.CONTROL in s.rules]
            step = plan.steps[i]
            self.assertEqual(step.injected, count)
            fault = plan.steps[i - 1].request["command"]
            self.assertEqual(fault["data"], {"failCommands": ["autoCompact"], "errorCode": 314})
            self.assertEqual(fault["mode"], {"times": count})
            self.assertEqual(plan.steps[i + 1].request["command"], {"configureFailPoint": "failCommand", "mode": "off"})
            self.assertEqual(plan.profile, "test-commands")
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            with patch.object(driver, "_live_calls", return_value="verified"):
                self.assertEqual(driver.live_compaction(None, 22051, plan, {}), "verified")
            invalid = replace(plan, steps=plan.steps[:i] + (replace(step, injected=0),) + plan.steps[i + 1:])
            with self.assertRaises(ValueError):
                driver.live_compaction(None, 22051, invalid, {})
            measured = {"history": plan.name, "step": i + 1, "calls": count + 1}
            observed = [(plan.name, i + 1, step)]
            with self.assertRaises(ValueError):
                reference_report.compaction_attempts([dict(measured, calls=count)], observed)
            self.assertEqual(reference_report.compaction_attempts([measured], observed), [measured])
            with patch.object(driver.time, "sleep"):
                for n in (0, count - 1):
                    early = Mock(side_effect=[result(step, True)] * n + [result(step)])
                    with self.assertRaises(Violation):
                        driver.compaction_action(step, early, {})
                complete = Mock(side_effect=[result(step, True)] * count + [result(step)])
                check(step.expect, driver.compaction_action(step, complete, {}), {})
                self.assertEqual(complete.call_count, count + 1)

    def test_canonical_program_and_counts_are_mandatory(self):
        observed = [(self.plan.name, i, step) for i, step in self.transitions]
        rows = [{"history": self.plan.name, "step": i, "calls": i} for i, _ in self.transitions]
        self.assertEqual(reference_report.compaction_attempts(rows, observed), rows)
        for bad in ([], rows[:1], rows[::-1], rows + rows[:1], [dict(rows[0], step=7), rows[1]],
                    *([dict(rows[0], calls=count), rows[1]] for count in (True, 0, 12, 2.5))):
            with self.assertRaises(ValueError):
                reference_report.compaction_attempts(bad, observed)
        with self.assertRaises(ValueError):
            driver.invoke(None, 22051, self.plan)
        i, transition = self.transitions[0]
        for altered in (replace(transition, retries=11), replace(transition, busy=transition.expect),
                        replace(transition, pause_ms=0)):
            steps = list(self.plan.steps)
            steps[i - 1] = altered
            wrong = replace(self.plan, steps=tuple(steps))
            with self.assertRaises(ValueError):
                contract.validate([wrong], contract.rulebook(), "client")
            with self.assertRaises(ValueError):
                driver.live_compaction(None, 22051, wrong, {})

    def test_report_records_actual_calls_independently_of_first_attempt(self):
        @contextmanager
        def application(_, port, plan, attempts):
            steps = iter(plan.steps)

            def advance():
                step = next(steps)
                if type(step) is m.Transition:
                    attempts["calls"] = 3 if step.request["command"]["autoCompact"] else 1
                return {}
            yield advance

        report = run.empty_counts()
        server = SimpleNamespace(profile="standalone", port=1)
        with redirect_stdout(io.StringIO()), patch.object(run.driver, "live_compaction", application), \
                patch.object(run, "check_public_result"):
            run.execute("mongodb", [self.plan], server, report, None)
        self.assertEqual(report["passedSteps"], len(self.plan.steps))
        self.assertEqual([(r["step"], r["calls"]) for r in report["compactionAttempts"]], [(8, 3), (9, 1)])
