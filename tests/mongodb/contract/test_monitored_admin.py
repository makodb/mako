"""Command admission, event identity and positive effects have separate witnesses."""

from dataclasses import replace
import unittest

from mongo80 import monitored_admin as examples
from mongo80.terms import Long, Violation, check
import run


class MonitoredAdmin(unittest.TestCase):
    def test_independent_denials_retain_command_error_identity(self):
        strict = examples.strict()
        self.assertEqual(tuple(s.command for s in strict.steps[1:]), examples.NAMES)
        for index, call in enumerate(strict.steps[1:], 2):
            self.assertEqual(call.request["database"], "admin")
            self.assertNotIn("apiStrict", call.request["command"])
            event, = call.expect.fields["events"]
            cmd = event["command"].fields
            self.assertEqual(cmd, {**call.request["command"], "apiVersion": "1", "apiStrict": True})
            body = {"ok": 0.0, "code": 323, "codeName": "APIStrictError", "errmsg": "excluded"}
            err = {"domain": "server", "code": 323, "message": "excluded"}
            actual = {"success": False, "reply": body, "events": [{**event, "command": cmd}], "error": err}
            check(call.expect, actual, {})
            for changed in ({"error": {**err, "code": 14}}, {"events": []},
                            {"reply": {**body, "codeName": "BadValue"}}, {"success": True}):
                with self.assertRaises(Violation):
                    check(call.expect, {**actual, **changed}, {})
            self.assertEqual(run.independent_tail(strict, index), index < len(strict.steps))
        changed = replace(strict, steps=strict.steps[:-1])
        self.assertFalse(run.independent_tail(changed, 2))

    def test_counters_track_the_two_namespaces(self):
        top = [s for s in examples.totals().steps if s.command == "top"]
        self.assertEqual(len(top), 4)
        for s, expected in zip(top[1:], ((1, 0), (1, 0), (0, 1)), strict=True):
            metrics = s.expect.fields["reply"].fields["totals"].fields
            self.assertEqual(len(metrics), 2)
            for key, delta in zip(("active", "idle"), expected, strict=True):
                metric = metrics["usage_monitored." + key].fields["total"].fields["count"].kind
                self.assertEqual(metric.delta, delta)
                env = {metric.previous.name: Long(12)}
                check(metric, Long(12 + delta), env)
                with self.assertRaises(Violation):
                    check(metric, Long(13 + delta), env)

    def test_settings_restored_and_log_reads_bracket_a_failure(self):
        steps = examples.level().steps
        self.assertEqual([s.request["command"]["logLevel"] for s in steps if s.command == "setParameter"], [2, 0])
        self.assertEqual([s.expect.fields["reply"].fields["logLevel"].value
                          for s in steps if s.command == "getParameter"], [0, 2, 0])
        log = examples.logs().steps
        self.assertEqual([s.expect.fields["success"] for s in log], [True, True, True, False, True, True, True])
        self.assertEqual(log[3].request["command"], {"getLog": "rs"})
        ordinary = list(examples.histories())[1:]
        for command in examples.NAMES:
            matches = [s for p in ordinary for s in p.steps if s.command == command and s.expect.fields["success"]]
            self.assertTrue(matches)
            for step in matches:
                event, = step.expect.fields["events"]
                self.assertEqual(event["name"], command)
                self.assertIn("apiVersion", event["command"].absent)
