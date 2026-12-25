"""Each find projection rejection keeps its valid control and original rows."""

from collections import Counter
from dataclasses import replace
import unittest

import operator_usage
from mongo80 import find_constraints as cases, operator_trials as trials, stable_client
from mongo80.terms import same_pattern
import run


class FindConstraints(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.cases(driver=False))
        cls.client = list(stable_client.ordinary(trials.monitored(h) for h in cases.cases(driver=True)))

    def test_unchanged_context_and_single_negative_command(self):
        names = Counter()
        for wire, client in zip(self.raw, self.client, strict=True):
            insert, before, rejected, read = wire.steps
            bad = client.steps[2]
            subject = rejected.subject
            self.assertEqual(subject, bad.subject)
            self.assertIs(type(subject), cases.Subject)
            self.assertEqual(wire.name, subject.name)
            self.assertEqual(client.name, "driver-" + subject.name)
            self.assertIn(cases.RULE, rejected.rules)
            self.assertIn(cases.CLIENT, bad.rules)
            self.assertFalse(set(rejected.rules).intersection(cases.PIPELINE))
            expected = dict(before.request)
            expected["projection"] = rejected.request["projection"]
            self.assertTrue(same_pattern(expected, rejected.request))
            self.assertFalse(same_pattern(before.request, rejected.request))
            for s in (before, rejected, client.steps[1], bad):
                (cmd, body, _), = operator_usage.commands(s)
                self.assertEqual(cmd, "find")
                self.assertIn(("expression", subject.operator), set(operator_usage.command(cmd, body)))
            self.assertTrue(same_pattern(read.expect.fields["cursor"].fields["firstBatch"],
                                         insert.request["documents"]))
            names[subject.operator] += 1
        self.assertEqual((len(names), names.total()), (151, 429))
        self.assertEqual(len({h.name for h in self.raw}), 429)

    def test_error_credit_does_not_follow_a_failed_control_or_readback(self):
        wire, client = self.raw[0], self.client[0]
        self.assertTrue(run.independent_tail(wire, 3))
        self.assertFalse(run.independent_tail(wire, 2))
        self.assertFalse(run.independent_tail(replace(wire, steps=wire.steps[1:]), 2))
        for failed, index in ((wire, 2), (wire, 3), (client, 3), (client, 4)):
            entries = [(s, not (h is failed and i == index), {"history": h.name, "step": i})
                       for h in (wire, client) for i, s in enumerate(h.steps, 1)]
            out = operator_usage.audit(entries)["constraints"]
            self.assertEqual(out["roles"]["expression"]["passedBoth"], 0)
            self.assertEqual(out["incomplete"], [{"history": wire.name, "raw": failed is client,
                                                  "driver": failed is wire}])
