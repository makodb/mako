from dataclasses import replace
from unittest.mock import patch
import unittest

import driver
from mongo80 import heartbeat_modes as m
from mongo80.terms import Unsupported, Violation, check


class FunctionMonitoring(unittest.TestCase):
    def test_process_markers_are_scoped_and_allowlisted(self):
        env = {k: "old" for variables in m.FAAS.values() for k in variables}
        env["LD_LIBRARY_PATH"] = "libs"
        plans = m.functions()
        self.assertEqual(len({p.name for p in plans}), 36)
        for plan in plans:
            with (patch.object(driver.build_driver, "env", return_value=dict(env)),
                  patch.object(driver.subprocess, "run", side_effect=OSError("stopped")) as run):
                with self.assertRaises(OSError):
                    driver.invoke("/unused", 11331, plan)
            self.assertEqual(run.call_args.kwargs["env"], {"LD_LIBRARY_PATH": "libs", **m.FAAS[plan.environment]})
            for wrong in (replace(plan, environment="bogus"), replace(plan, mode="unknown")):
                with self.assertRaises(ValueError):
                    driver.connection_string(11331, wrong, None)
        for args in (("other", "auto"), ("vercel", "default")):
            with self.assertRaises(Unsupported):
                m.function_history(*args)

    def test_write_pair_and_observations_are_independent(self):
        for plan in m.functions():
            insert, delete, push, destroy = plan.steps[-4:]
            added = insert.request["command"]
            removed = delete.request["command"]
            self.assertEqual(added["insert"], removed["delete"])
            self.assertEqual(removed["deletes"], [{"q": added["documents"][0], "limit": 1}])
            self.assertEqual([insert.command, delete.command], ["insert", "delete"])
            self.assertTrue(destroy.request["summarizeHeartbeats"])
            automatic = plan.mode in (None, "auto")
            stream = plan.mode == "stream" or (automatic and plan.environment in ("conflict", "unrelated"))
            report = {"success": True, "events": [], "logs": []}
            sequence = [{m.START: False}, {m.SUCCESS: False}, {m.START: stream}]
            for step, expected, other in (
                    (push, {"discovery": sequence}, {"discovery": [*sequence[:2], {m.START: not stream}]}),
                    (destroy, {"anyAwaited": stream}, {"anyAwaited": not stream})):
                check(step.expect, {**report, **expected}, {})
                for bad in ({}, other):
                    with self.assertRaises(Violation):
                        check(step.expect, {**report, **bad}, {})
                split = automatic and plan.environment == "function"
                if split:
                    self.assertEqual(step.review.rule, m.RELEASE)
                    check(step.review.expect, {**report, **other}, {})
                    with self.assertRaises(Violation):
                        check(step.review.expect, {**report, **expected}, {})
                else:
                    self.assertFalse(hasattr(step, "review"))
            self.assertEqual([i for i in range(10) if m.independent(plan, i)], [7, 8] if split else [])
            self.assertFalse(m.independent(replace(plan, steps=plan.steps[:-1]), 7))
            self.assertFalse(m.independent(plan, 7.0))
