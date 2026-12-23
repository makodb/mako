from copy import deepcopy
from dataclasses import replace
import unittest

import auth_monitor_target
import auth_target
from mongo80 import auth_monitor as monitor
from mongo80.terms import Violation, check
import obligations
import published_auth_monitor as audit
import run
import sources


class AuthenticatedMonitoring(unittest.TestCase):
    def test_auth_gate_does_not_promote_the_adjacent_non_auth_case(self):
        cases = [(row, entry) for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                 if audit.selected(row)]
        self.assertEqual(len(cases), 7)
        self.assertEqual(sum(len(e["sites"]) for _, e in cases), 69)
        for row, entry in cases:
            obligations.check_case(row, entry)
            self.assertEqual(entry["sites"][0]["serverHistory"], row["history"])
            self.assertFalse(audit.selected({**row, "testIndex": 1}))
            invalid = {**row, "testRequirements": [{"auth": False}]}
            with self.assertRaises(ValueError):
                audit.linked(invalid)

    def test_observer_requires_a_single_recovery_and_never_inserts_the_first_batch(self):
        for name in monitor.ERRORS:
            step, = monitor.program(name).steps
            expected = step.expect
            accepted = monitor.SEED + monitor.RETRY
            reply = {**expected, "after": accepted, "faults": 1}
            check(expected, reply, {})
            for key, value in (("faults", 0), ("unknown", 0), ("cleared", 2), ("events", []),
                               ("after", accepted + monitor.DENIED), ("after", monitor.SEED)):
                with self.assertRaises(Violation):
                    check(expected, {**reply, key: value}, {})

    def test_background_population_needs_no_explicit_checkout(self):
        checkout, fill = (monitor.program(name).steps[0] for name in (monitor.CHECKOUT, monitor.BACKGROUND))
        self.assertNotIn("rejected", fill.request)
        self.assertNotIn("events", fill.expect)
        self.assertEqual(fill.request["options"]["minPoolSize"], 1)
        events = checkout.expect["events"]
        with self.assertRaises(Violation):
            check(events, [events[0], events[2], events[1]], {})

    def test_fixed_single_host_with_encrypted_transport_and_fresh_process(self):
        opts = auth_target.settings(27017, "ca", single=True)
        self.assertNotIn("replicaSet", opts)
        self.assertTrue(opts["tls"] and opts["directConnection"])
        plans = monitor.histories()
        self.assertEqual(list(run.deployments(plans)), [(monitor.PROFILE, [p]) for p in plans])
        plan = plans[0]
        step, = deepcopy(plan.steps)
        step.request["control"]["mode"] = "alwaysOn"
        with self.assertRaisesRegex(ValueError, "authenticated monitoring schedule"):
            list(run.deployments([replace(plan, steps=(step,))]))

    def test_only_the_verified_order_mismatch_gets_a_constant_diagnostic(self):
        plan = monitor.program(monitor.CHECKOUT)
        step, = plan.steps
        first, clear, closed = step.expect["events"]
        wrong = {**step.expect, "faults": 1, "events": [first, closed, clear]}
        with self.assertRaises(auth_monitor_target.ClosedBeforeClear):
            auth_monitor_target.verify(plan, wrong)
        with self.assertRaises(Violation) as problem:
            auth_monitor_target.verify(plan, {**wrong, "faults": 2})
        self.assertIs(type(problem.exception), Violation)
        import logging
        log = logging.LogRecord("pymongo.client", logging.ERROR, "", 1, "token %s", ("fake",),
                                (ValueError, ValueError("private"), None))
        self.assertTrue(auth_monitor_target.protect_background_log(log))
        self.assertIsNone(log.exc_info)
        self.assertNotIn("fake", log.getMessage())
