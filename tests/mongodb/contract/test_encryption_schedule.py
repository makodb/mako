"""A private encryption case runs with its own bootstrap and preserves result ordering."""

from dataclasses import replace
from threading import Barrier, current_thread
import unittest
from unittest.mock import patch

from mongo80 import key_vault, kms_inputs, queryable, replica
import run


class EncryptionSchedule(unittest.TestCase):
    def pairs(self):
        vault = next(kms_inputs.histories())
        qe = run.contract.queryable_programs()[0]
        return [(vault.profile, [key_vault.bootstrap(), vault]), (qe.profile, [queryable.bootstrap(), qe])]

    def test_one_program_of_the_correct_type_per_setup(self):
        (v, (av, bv)), (q, (aq, bq)) = self.pairs()
        for profile, (setup, case) in ((v, (av, bv)), (q, (aq, bq))):
            self.assertTrue(run.private_encryption_group(profile, [setup, case]))
            for group in ([setup], [case], [case, setup], [setup, case, case], [replica.bootstrap(), case],
                          [replace(setup, profile="replica"), case], [setup, replace(case, profile="replica")]):
                self.assertFalse(run.private_encryption_group(profile, group))
        self.assertFalse(run.private_encryption_group(v, [av, replace(bq, profile=v)]))
        self.assertFalse(run.private_encryption_group(q, [aq, replace(bv, profile=q)]))
        self.assertFalse(run.private_encryption_group("replica", [replica.bootstrap(), bv]))

    def test_worker_keeps_each_bootstrap_with_its_case_and_counts_it_once(self):
        caller, barrier = current_thread(), Barrier(2, timeout=5)
        pairs = self.pairs()

        def record(target, binary, profile, group, report, adapter):
            self.assertIsNot(current_thread(), caller)
            self.assertIn((profile, group), pairs)
            barrier.wait()
            report["passedHistories"] = len(group)
            report["passedSteps"] = sum(len(p.steps) for p in group)
            report["sourceReviews"] = [group[1].name]

        with patch.object(run, "mongo_workers", return_value=2), patch.object(run, "run_group", record):
            result = run.evaluate_groups("mongodb", None, pairs, None)
        self.assertEqual(result["passedHistories"], 4)
        self.assertEqual(result["passedSteps"], sum(len(p.steps) for _, group in pairs for p in group))
        self.assertEqual(result["sourceReviews"], [group[-1].name for _, group in pairs])
        self.assertEqual([(r["profile"], r["first"], r["last"]) for r in result["deploymentTimes"]],
                         [(k, first.name, last.name) for k, (first, last) in pairs])
