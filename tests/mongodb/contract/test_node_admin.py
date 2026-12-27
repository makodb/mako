from dataclasses import replace
import unittest

import contract
import run
from mongo80 import node_admin as actions, replica
from mongo80.terms import Violation, check


class NodeAdminTests(unittest.TestCase):
    def test_never_schedules_a_version_change(self):
        for plan in actions.histories():
            for i, step in enumerate(plan.steps):
                if step.command != actions.FCV:
                    continue
                self.assertEqual(step.request[actions.FCV], "8.0")
                self.assertEqual(plan.steps[i - 1], actions.version())
                self.assertEqual(plan.steps[i + 1], actions.version())
                changed = replace(step, request={**step.request, actions.FCV: "7.0"})
                with self.assertRaisesRegex(ValueError, "private node"):
                    contract.validate([replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i + 1:]))],
                                      contract.rulebook())
        with self.assertRaises(Violation):
            check(actions.version().expect, {"ok": 1, "featureCompatibilityVersion": {"version": "7.0"}}, {})

    def test_no_confirmation_cannot_be_reported_as_success(self):
        for supplied in (True, False):
            step = actions.missing_confirm(supplied).steps[1]
            self.assertEqual("confirm" in step.request, supplied)
            for invalid in ({"ok": 1}, {"ok": 0}, {"ok": 0, "errmsg": ""}):
                with self.assertRaises(Violation):
                    check(step.expect, invalid, {})

    def test_only_local_targets_and_isolated_replicas(self):
        for profile in ("standalone", "replica"):
            step = actions.outgoing(profile).steps[-2]
            hosts = ["localhost"] if profile == "standalone" else ["localhost", replica.MEMBER]
            self.assertEqual(step.request["hostAndPort"], hosts)
        for profile, group in run.deployments(run.selected("node-admin", None)):
            if profile == "replica":
                self.assertEqual(group[0], replica.bootstrap())
                self.assertEqual(len(group), 2)
            else:
                self.assertEqual(len(group), 1)

    def test_each_action_requires_its_own_cluster_grant(self):
        checks = [c for c in actions.permissions().steps if c.command in (actions.FCV, actions.DROP)]
        self.assertEqual([c.expect.fields["success"] for c in checks], [True, False, False, True])
        for c in checks[1:3]:
            with self.assertRaises(Violation):
                check(c.expect.fields["reply"], {"ok": 0, "code": 26, "errmsg": "other"}, {})
