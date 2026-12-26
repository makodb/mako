from dataclasses import replace
from unittest.mock import patch
from urllib.parse import parse_qs, urlparse
import unittest

import contract
import driver
import sources
from mongo80 import heartbeat_modes as model
from mongo80.terms import ElapsedMillis, Long, Unsupported, Violation, check


class HeartbeatModes(unittest.TestCase):
    def test_source_versions_and_uri(self):
        plans = contract.compile_plans("heartbeat-modes")
        self.assertEqual(list(plans), model.histories())
        entries = [r for r in sources.rows("unified") if r["suite"] == model.SUITE + ".json"]
        self.assertEqual({r["testIndex"] for r in entries if "history" in r}, {0, 2, 4, 5})
        for i in (1, 3, True):
            with self.assertRaises(Unsupported):
                model.history(i)
        for plan in plans:
            options = parse_qs(urlparse(driver.connection_string(11001, plan, None)).query)
            self.assertEqual(options.get("serverMonitoringMode"), [plan.mode] if plan.mode else None)
            self.assertEqual(options.get("heartbeatFrequencyMS"), [str(plan.heartbeat_ms)] if plan.heartbeat_ms else None)
            with self.assertRaises(ValueError):
                driver.connection_string(11001, replace(plan, heartbeat_ms=1234), None)

    def test_non_serverless_constraint_is_scoped_to_the_subprocess(self):
        env = {"K_SERVICE": "host", "AWS_LAMBDA_RUNTIME_API": "host", "LD_LIBRARY_PATH": "libs"}
        with (patch.object(driver.build_driver, "env", return_value=dict(env)),
              patch.object(driver.subprocess, "run", side_effect=OSError("stopped")) as run):
            with self.assertRaises(OSError):
                driver.invoke("/unused", 11331, model.history(0))
        self.assertEqual(run.call_args.args[0][-1], "--pool")
        self.assertEqual(run.call_args.kwargs["env"], {"LD_LIBRARY_PATH": "libs"})

    def test_second_start_must_follow_the_mode(self):
        for i in (0, 2, 4):
            plan = model.history(i)
            event, = plan.steps[4].expect.fields["events"]
            started = {"name": "ping", "database": model.DATABASE, "operationId": Long(12), "command": {"ping": 1}}
            check(event, started, {})
            with self.assertRaises(Violation):
                check(event, {**started, "operationId": 12}, {})
            wait = plan.steps[-2]
            self.assertEqual(wait.request["prefix"], 3)
            sequence = [{model.START: False}, {model.SUCCESS: False}, {model.START: i != 4}]
            expected = wait.expect.fields["discovery"]
            check(expected, sequence, {})
            for wrong in (sequence[:-1], sequence[1:], sequence[::-1] if i != 4 else sequence[1:] + sequence[:1],
                          sequence[:2] + [{model.START: i == 4}]):
                with self.assertRaises(Violation):
                    check(expected, wrong, {})

    def test_short_wait_or_second_heartbeat_fails_quiet_poll(self):
        plan = model.history(5)
        wait = plan.steps[-2]
        self.assertEqual(wait.expect.fields["elapsedMS"], ElapsedMillis(500))
        self.assertFalse(any(step.command for step in plan.steps))
        record = {**wait.expect.fields, "elapsedMS": Long(501)}
        check(wait.expect, record, {})
        for invalid in ({"heartbeatStarts": 2}, {"elapsedMS": Long(499)}, {"elapsedMS": True},
                        {"discovery": [{model.START: False}]}):
            with self.assertRaises(Violation):
                check(wait.expect, {**record, **invalid}, {})
        with self.assertRaises(Unsupported):
            ElapsedMillis(0)
