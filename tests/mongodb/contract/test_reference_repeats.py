"""A successful repeat supplies evidence without replacing a prior failure."""

from copy import deepcopy
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import reference_repeats as repeats
from unexamined import withheld_reviews


class RepeatEvidence(unittest.TestCase):
    def setUp(self):
        failure = dict(history="read", step=2, command="find", profile="router", type="violation")
        self.audit = dict(specSHA256="spec", harnessSHA256="harness", suites=[
            dict(reportSHA256="a" * 64, target="mongodb", timeUTC="2026-12-25T01:00:00+00:00",
                 steps=dict(total=3, passed=1, failed=1, unconfirmed=0, blocked=0, uncheckedAfterFailure=1),
                 failures=[failure], uncheckedPositions=[dict(history="read", step=3, command="count",
                                                              profile="router")])])
        row = dict(history="read", historySHA256="plan", historySteps=3, originalCommand="find", originalStep=2,
                   originalType="violation", originalContinued=False, reportSHA256="b" * 64,
                   scheduled=2, timeUTC="2026-12-25T02:00:00+00:00", verdict="public-difference",
                   independent=[dict(history="read", step=2, matched=False)],
                   steps=dict(total=7, passed=7, failed=0, unconfirmed=0, blocked=0, uncheckedAfterFailure=0))
        self.focus = dict(contract="spec", harness="harness", revision="commit", originalReportSHA256="a" * 64,
                          originalUTC="2026-12-25T01:00:00+00:00", reruns=[row])

    def collect(self):
        with patch.object(repeats, "specification"):
            return repeats.reconcile(self.audit, self.focus, "commit", {"histories.sha256": b"plan  read\n"})

    def test_keeps_original_counts_and_separate_predicates(self):
        copy = deepcopy(self.audit)
        self.assertEqual(self.collect(), {"previouslyUnchecked": 1, "independentDifferences": 1,
                                          "primaryStepsIncludingSetup": 7, "repeatedHistories": 1})
        self.assertEqual(self.audit, copy)

    def test_missing_duplicate_or_mismatched_repeat(self):
        row, = self.focus["reruns"]
        for bad in ([], [row, row], [dict(row, historySHA256="different")], [dict(row, reportSHA256="a" * 64)],
                    [dict(row, historySteps=4)], [dict(row, originalContinued=True)], [dict(row, verdict="passed")],
                    [dict(row, timeUTC=self.focus["originalUTC"])], [dict(row, steps=dict(row["steps"], passed=6))]):
            self.focus["reruns"] = bad
            with self.assertRaises(ValueError):
                self.collect()

    def test_check_at_stop_and_later_check_are_unverified(self):
        step = SimpleNamespace(review=SimpleNamespace(rule="other"))
        plan = SimpleNamespace(name="read", steps=[step, step, step])
        failures = self.audit["suites"][0]["failures"]
        rules = {"other": {"publishedAgainst": "anchor"}}
        pending = withheld_reviews([plan], failures, rules)
        self.assertEqual([c["step"] for c in pending["uncheckedComparisons"]], [2, 3])
        self.assertFalse(withheld_reviews([plan], [dict(failures[0], continued=True)], rules))
        self.assertFalse(withheld_reviews([plan], [dict(failures[0], terminalReview=True)], rules))
