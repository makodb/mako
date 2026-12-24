from dataclasses import replace
import unittest

import contract
from mongo80 import version_phases as fp
from mongo80.terms import Violation, check


class VersionPhases(unittest.TestCase):
    def test_no_downgrade_and_one_bound_timestamp(self):
        for plan in fp.histories():
            for step in plan.steps:
                if step.command == fp.node.FCV:
                    self.assertEqual(step.request[step.command], "8.0")
        plan = fp.sequence()
        commands = [s.request for s in plan.steps if s.command == fp.node.FCV]
        self.assertEqual([r["phase"] for r in commands], list(fp.PHASES))
        for cmd in commands:
            self.assertEqual(cmd["changeTimestamp"], fp.STAMP)
            self.assertNotIn("confirm", cmd)
        bad = tuple(replace(s, request={**s.request, fp.node.FCV: "7.0"})
                    if s.command == fp.node.FCV else s for s in plan.steps)
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, steps=bad)], contract.rulebook())

    def test_confirmation_does_not_erase_the_shard_scope_question(self):
        cases = [p.steps[1] for p in fp.histories() if p.name.startswith("phases_unsharded_")]
        self.assertEqual([s.request["phase"] for s in cases], list(fp.PHASES))
        for step in cases:
            self.assertIn("phases.noop", step.rules)
            self.assertEqual(step.review.rule, "phases.scope")
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 2, "errmsg": "bad phase"}, {})

    def test_start_controls_retain_the_other_phase_fields_and_confirm(self):
        plan, = (p for p in fp.histories() if p.name == "phases_unsharded_start")
        control, *bad = plan.steps[1::2]
        self.assertEqual([s.request for s in bad], [
            {**control.request, k: value} for k, value in
            (("phase", "commit"), ("phase", 1), ("changeTimestamp", 1), ("fromConfigServer", {}))])
        self.assertEqual(plan.steps[::2], (fp.state(shard=False),) * 6)

    def test_pending_or_old_version_is_not_stable(self):
        for extra in ({"version": "7.0"}, {"targetVersion": "8.0"}, {"previousVersion": "8.0"}):
            with self.assertRaises(Violation):
                check(fp.state().expect, {"ok": 1, "featureCompatibilityVersion": {"version": "8.0", **extra}}, {})
