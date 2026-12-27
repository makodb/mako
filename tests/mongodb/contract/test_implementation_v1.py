"""A single implementation report must justify every applicable V1 position."""

from types import SimpleNamespace
import unittest
from unittest.mock import patch

import core_v1
import implementation_v1 as impl


class ImplementationV1(unittest.TestCase):
    def setUp(self):
        ordinary = SimpleNamespace(name="ordinary", steps=[object()])
        restart = SimpleNamespace(name="restart", steps=[object(), SimpleNamespace(reopen_before=True)])
        self.plans = [ordinary, restart]
        self.index = {"historySHA256": {"ordinary": "a", "restart": "b"}}

    def test_reopen_is_the_only_memory_exclusion(self):
        self.assertEqual(impl.selection("durable", self.plans), (self.plans, []))
        self.assertEqual(impl.selection("memory", self.plans), (self.plans[:1], ["restart"]))
        with self.assertRaises(ValueError):
            impl.selection("mongodb", self.plans)

    def test_no_credit_for_subsets_other_targets_or_changed_identity(self):
        report = dict(target="durable", suite="core-v1", wholeSuite=True,
                      inapplicable=[], historySHA256=self.index["historySHA256"],
                      specSHA256="spec", harnessSHA256="runner", implementationSHA256="code")
        with (patch.object(impl.contract, "contract_id", return_value="spec"),
              patch.object(impl.contract, "harness_id", return_value="runner"),
              patch.object(impl, "source_id", return_value="code")):
            for field, value in (("wholeSuite", False), ("suite", "all"), ("target", "mongodb"),
                                 ("target", "memory"), ("historySHA256", {"ordinary": "a"}),
                                 ("inapplicable", ["restart"]), ("specSHA256", "stale"),
                                 ("harnessSHA256", "stale"), ("implementationSHA256", "stale")):
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    impl.validate({**report, field: value}, "durable", self.plans, [], self.index)

    def test_memory_exclusion_cannot_relax_a_durable_or_reference_run(self):
        report = dict(wholeSuite=True, inapplicable=["restart"], failures=[], blocked=[], sourceReviews=[],
                      mandatoryReviews={}, passedSteps=1, steps=1, passedHistories=1, histories=1,
                      publishedChecks=[dict(rule="alternative", matched=False)], publishedExamples=[])
        core_v1.clean(report, ["alternative"], skipped=["restart"])
        for skipped in ([], ["other"], ["restart", "ordinary"]):
            with self.assertRaisesRegex(ValueError, "incomplete"):
                core_v1.clean(report, ["alternative"], skipped=skipped)
        with self.assertRaisesRegex(ValueError, "incomplete"):
            core_v1.clean(report, ["alternative"])
        with self.assertRaisesRegex(ValueError, "incomplete"):
            core_v1.clean({**report, "passedSteps": 0}, ["alternative"], skipped=["restart"])
