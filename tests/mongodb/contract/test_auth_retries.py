from copy import deepcopy
from dataclasses import replace
import unittest

import auth_target
import contract
from mongo80 import auth_retries as retry
from mongo80.terms import Violation, check
import obligations
import published_auth_retries as published
import run
import sources


class AuthenticatedRetry(unittest.TestCase):
    def test_both_titles_have_the_same_close_and_separate_server_control(self):
        for suite, shapes in retry.OPERATIONS.items():
            for i in range(len(shapes)):
                first = retry.program(suite, i * 2)
                second = retry.program(suite, i * 2 + 1)
                server = retry.program(suite, i * 2, shutdown=True)
                self.assertEqual(first.steps, second.steps)
                self.assertEqual(first.steps[0].request["timing"], {"serverSelectionTimeoutMS": 30000})
                self.assertEqual(server.steps[0].request["timing"],
                                 {"serverSelectionTimeoutMS": 30000, "heartbeatFrequencyMS": 1000})
                self.assertNotEqual(first.name, second.name)
                a = first.steps[0].request["control"]["data"]
                b = server.steps[0].request["control"]["data"]
                self.assertIs(a["closeConnection"], True)
                self.assertNotIn("errorCode", a)
                self.assertNotIn("closeConnection", b)
                self.assertEqual(b["errorCode"], 91)
                self.assertEqual(b.get("errorLabels"), ["RetryableWriteError"] if suite == retry.WRITE else None)
                for data in (a, b):
                    self.assertEqual(data["appName"], retry.APP[suite])
                    self.assertEqual(data["failCommands"], ["ping", "saslContinue"])

    def test_precise_events_fault_count_and_final_state_are_all_required(self):
        step, = retry.program(retry.WRITE, 0).steps
        expected = step.expect
        actual = {**expected, "faults": 2, "after": [retry.BULK, retry.DOCS[0]]}
        check(expected, actual, {})
        for key, value in (("after", retry.DOCS[:1]), ("success", False), ("faults", 1), ("disabled", False),
                           ("events", actual["events"][1:]), ("pingError", 91),
                           ("checkout", actual["checkout"] * 2), ("checkout", actual["checkout"][:3])):
            with self.assertRaises(Violation):
                check(expected, {**actual, key: value}, {})

    def test_authenticated_paths_and_preconditions_cannot_be_substituted(self):
        cases = [r for r in sources.rows("unified") if r["suite"] in published.SUITES]
        sites = [r for r in sources.rows("assertions") if r["suite"] in published.SUITES]
        self.assertEqual(len(cases), 52)
        for row, entry in zip(cases, sites, strict=True):
            obligations.check_case(row, entry)
            self.assertEqual(len(entry["sites"]), 13)
            control, *observed = entry["sites"]
            self.assertEqual(control["serverHistory"], row["history"])
            self.assertEqual(control["basis"], "serverInstallation")
            self.assertTrue(all(site["status"] == "modeled" and site["basis"].startswith("authenticated/")
                                for site in observed))
        with self.assertRaises(ValueError):
            published.linked({**cases[0], "fileRequirements": [{"auth": False}]})
        wrong = deepcopy(sites[0])
        wrong["sites"][3]["ignoreExtra"] = True
        with self.assertRaisesRegex(ValueError, "authenticated event"):
            obligations.check_case(cases[0], wrong)

    def test_tls_and_credentials_are_scoped_to_one_program(self):
        base = retry.bootstrap()
        a, b = retry.histories()[:2]
        self.assertEqual(run.selected(retry.SUITE, a.name), [base, a])
        groups = list(run.deployments([base, a, b]))
        self.assertEqual(groups, [(retry.PROFILE, [base, p]) for p in (a, b)])
        self.assertTrue(auth_target.settings(27017, "ca")["tls"])
        step, = a.steps
        altered = replace(step, request={**step.request, "appName": "another"})
        with self.assertRaisesRegex(ValueError, "authenticated retry schedule"):
            list(run.deployments([base, replace(a, steps=(altered,))]))
        self.assertTrue(set(contract.compile_plans(retry.SUITE)[0].steps[1].rules) >= {"wire.tls"})
        self.assertFalse(any(p.profile == retry.PROFILE for p in contract.compile_plans("all")))
