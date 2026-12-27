from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import router_retries as model, server_routers
from mongo80.terms import Long, Violation, check


class RetryRouters(unittest.TestCase):
    def test_endpoint_configuration_and_exact_control_schedules(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans("retry-routers"))
        for plan in plans:
            self.assertEqual(run.selected("retry-routers", plan.name), [server_routers.bootstrap(), plan])
            uri = driver.connection_string((23141, 23142), plan, None)
            reads = plan.suite == model.READS
            self.assertIn("retryWrites=" + str(not reads).lower(), uri)
            self.assertIn("retryReads=" + str(reads).lower(), uri)
            self.assertIn("directConnection=false", uri)
            self.assertEqual("127.0.0.1:23142" in uri, not model.one_seed(plan))
            for altered in (replace(plan, retry_writes=reads), replace(plan, steps=plan.steps[:-1])):
                with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                    driver.connection_string((23141, 23142), altered, None)
            with self.assertRaisesRegex(ValueError, "distinct private router"):
                driver.connection_string((23141, 23141), plan, None)

    def test_read_callbacks_and_identical_unnumbered_commands(self):
        for single in (True, False):
            plan = model.read(single)
            step, = (s for s in plan.steps if s.request.get("observeAttemptPorts"))
            self.assertEqual(step.command, "find")
            events = step.expect.fields["events"]
            self.assertEqual(len(events), 2)
            self.assertEqual(step.expect.fields["success"], single)
            for e in events:
                self.assertIn("txnNumber", e["command"].absent)
            for s in plan.steps:
                if s.command == "configureFailPoint" and s.request["command"]["mode"] != "off":
                    self.assertEqual(s.request["command"]["data"], {"failCommands": ["find"], "errorCode": 6})

    def test_both_disable_replies_are_required_to_reuse_the_deployment(self):
        plan = model.history(False)
        results = [{"success": True, "reply": {"ok": 1.0}} for _ in plan.steps]
        self.assertTrue(run.controls_disabled(plan, results))
        ends = [i for i, s in enumerate(plan.steps) if s.request.get("command", {}).get("mode") == "off"]
        self.assertEqual(len(ends), 2)
        for i in ends:
            corrupted = list(results)
            corrupted[i] = {"success": False, "reply": {"ok": 0.0}}
            self.assertFalse(run.controls_disabled(plan, corrupted))
            step = plan.steps[i]
            changed = replace(step, request={**step.request, "clientSlot": 3 - step.request["clientSlot"]})
            broken = replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i+1:]))
            with self.assertRaises(ValueError):
                run.controls_disabled(broken, results)

    def test_failed_pairs_must_be_on_the_two_controlled_routers_in_either_order(self):
        failure = {"ok": 0, "code": 6, "errmsg": "unreachable", "errorLabels": ["RetryableWriteError"]}

        def pair(port, i):
            base = {"commandName": "insert", "port": port, "requestId": Long(i)}
            return [{**base, "phase": "started"},
                    {**base, "phase": "failed", "streamSocket": False, "failure": failure}]

        def match(a, b):
            value = pair(a, 21) + pair(b, 22)
            check(model.callbacks("insert", False), value, {"routerOne": 23141, "routerTwo": 23142})

        match(23142, 23141)
        match(23141, 23142)
        for a, b in ((23141, 23141), (23142, 23142), (23141, 23143)):
            with self.assertRaises(Violation):
                match(a, b)
