from dataclasses import replace
from urllib.parse import parse_qs, urlparse
import unittest

import contract
import driver
import sources
from mongo80 import command_logs, heartbeat_outage as outage, topology_logs
from mongo80.terms import Unsupported, Violation, check


class HeartbeatOutage(unittest.TestCase):
    def test_failure_programs_are_private_and_scoped_to_the_application(self):
        names = set()
        for case in outage.CASES:
            plan, script = case.compile()
            names.add(plan.name)
            self.assertFalse(script)
            port = 12345 if case.seeds == 1 else (12345, 23456, 34567)
            uri = urlparse(driver.connection_string(port, plan, None))
            self.assertEqual(parse_qs(uri.query)["appName"], [outage.APPLICATION])
            self.assertEqual(len(uri.netloc.split(",")), case.seeds)
            with self.assertRaises(ValueError):
                driver.connection_string(port, replace(plan, application="other"), None)
            with self.assertRaises(Unsupported):
                replace(case, seeds=2).compile()
            with self.assertRaises(ValueError):
                contract.validate([plan], contract.rulebook(), "client")
            wait, destroy = plan.steps[-2:]
            self.assertEqual(wait.request["waitFor"], "failed")
            check(wait.expect.fields["matchedBeats"], [False], {})
            with self.assertRaises(Violation):
                check(wait.expect.fields["matchedBeats"], [True], {})
            last = destroy.expect.fields["logs"][-1]["calls"]
            self.assertEqual(last[topology_logs.GET_MESSAGE], topology_logs.FAIL)
            self.assertIn("failure", last[command_logs.DATA].fields)
        self.assertEqual(len(names), 3)
        self.assertTrue(names.isdisjoint(p.name for p in contract.compile_plans("all")))
        entries = [(r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                   if r.get("history") in names]
        self.assertEqual(len(entries), 3)
        for row, entry in entries:
            ids = [s for s in entry["sites"] if s.get("basis") == "driverLogs"]
            self.assertEqual([s["subject"] for s in ids], ["client", "topology"])
            self.assertTrue(all(s["observerHistory"] == row["poolObserver"]["history"] for s in ids))
            control, = [s for s in entry["sites"] if s["subject"] == "failPoint"]
            self.assertEqual(control["serverHistory"], "native-" + row["history"])
            self.assertEqual(control["basis"], "serverInstallation")
