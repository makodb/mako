"""Preserve catalog and analyzer state after rejected command settings."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import sampling_option_pairs as cases, stable_client
from mongo80.terms import Bind, Long, Ref, Violation, check


class SamplingOptions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_pairs_and_client_paths(self):
        _, manual = ledger.options(self.raw)
        options = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, self.raw)
        self.assertEqual(options["totals"]["typePair"]["planned"], 3)
        self.assertEqual({r["path"] for r in options["options"] if "valuePair" in r}, {"mode", "samplesPerSecond"})
        self.assertEqual([h.profile for h in self.raw], ["replica", "replica", "router"])
        for raw, client in zip(self.raw, self.client, strict=True):
            self.assertEqual(client.profile, raw.profile)
            for i, (step, call) in enumerate(zip(raw.steps, client.steps, strict=True), 1):
                self.assertEqual(step.command, call.command)
                self.assertEqual("client.option_direct" in call.rules, raw.profile == "replica")
                if step.invalid_type:
                    self.assertTrue(run.independent_tail(raw, i))
                    self.assertTrue(run.independent_tail(client, i))
                    self.assertFalse(run.independent_tail(replace(client, steps=client.steps[:-1]), i))
                    self.assertFalse(call.expect.fields["success"])

    def test_compaction_queue_survives_until_control(self):
        plan = self.raw[0]
        before, after = [s for s in plan.steps if "qe.rename" in s.rules]
        def identity(step):
            return step.expect.fields["cursor"].fields["firstBatch"][0].fields["info"].fields["uuid"]
        self.assertIsInstance(identity(before), Bind)
        self.assertIsInstance(identity(after), Ref)
        self.assertEqual(identity(before).name, identity(after).name)
        bad, good = (s for s in plan.steps if s.command == cases.catalog.COMPACT)
        self.assertLess(plan.steps.index(before), plan.steps.index(bad))
        self.assertLess(plan.steps.index(bad), plan.steps.index(after))
        self.assertLess(plan.steps.index(after), plan.steps.index(good))
        self.assertIn("stats", bad.expect.absent)
        stats = cases.catalog.statistics()
        check(good.expect, {"ok": 1, "stats": stats}, {})
        stats["esc"]["inserted"] = Long(1)
        with self.assertRaises(Violation):
            check(good.expect, {"ok": 1, "stats": stats}, {})

    def test_old_rate_at_each_transition(self):
        for plan in self.raw[1:]:
            self.assertEqual([s.invalid_type for s in plan.steps[2:4]], ["mode", "samplesPerSecond"])
            for step, old, new in zip(plan.steps[-3:], (0.5, 5.0, 50.0), (5.0, 50.0, None), strict=True):
                current = cases.query.full(new) if new else cases.query.OFF
                reply = {"ok": 1, "oldConfiguration": cases.query.full(old), "newConfiguration": current}
                check(step.expect, reply, {})
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, "oldConfiguration": cases.query.OFF}, {})
