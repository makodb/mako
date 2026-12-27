import unittest

import run
from mongo80 import replica, session_context as scope, sessions
from mongo80.terms import Unsupported


class SessionContext(unittest.TestCase):
    def test_identity_selects_which_cursor_closes(self):
        for case, closed in (("users", [True, True]), ("roles", [True, True]), ("direct", [False, False]),
                             ("bound", [True, False]), ("other", [False, False])):
            plan = scope.program(case)
            steps = [s for s in plan.steps if s.command == "getMore"]
            self.assertEqual(["code" in s.expect.fields for s in steps], closed)
            for s in steps:
                self.assertEqual(s.review is not None, case in ("users", "roles"))
                if s.review:
                    self.assertEqual(s.expect.fields["code"].value, 43)
                    self.assertEqual(len(s.review.expect.fields["cursor"].fields["nextBatch"]), 4)
            if case in ("bound", "other"):
                cmd, = [s for s in plan.steps if s.command == scope.PATTERN]
                pattern, = cmd.request[scope.PATTERN]
                self.assertEqual(pattern["lsid"]["uid"], sessions.ANONYMOUS)
                self.assertEqual(pattern["lsid"]["id"] == sessions.UNUSED, case == "other")
        with self.assertRaises(Unsupported):
            scope.program("unknown")

    def test_each_termination_runs_on_a_clean_replica(self):
        groups = list(run.deployments(run.selected(scope.SUITE, None)))
        self.assertEqual(len(groups), 5)
        for profile, (bootstrap, plan) in groups:
            self.assertEqual(profile, "replica")
            self.assertEqual(bootstrap.name, replica.SETUPS[profile])
            self.assertTrue(plan.name.startswith("sessions-context_"))
