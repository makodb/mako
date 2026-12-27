from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import causal_programs as model
from mongo80.terms import Ref, Timestamp, Violation, check


def observed(plan):
    return [s for s in plan.steps if "observeTimes" in s.request]


class CausalProgramTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.causal_cases()

    def test_published_examples_cover_exactly_the_allowed_writes(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith("causal_consistency/")]
        self.assertEqual(len(rows), 18)
        self.assertEqual(len(self.plans), 18)
        self.assertEqual({p.name for p in self.plans}, {r["history"] for r in rows})
        self.assertEqual([r["testIndex"] for r in rows if "wildcardCommandOnly" in r["checked"]], [15])
        names = set()
        for plan in self.plans:
            self.assertEqual(plan.profile, "replica")
            self.assertFalse(plan.retry_writes)
            session, = (s.expect.fields["lsid"]["id"] for s in plan.steps
                        if s.request["api"] == "mongoc_client_session_get_lsid")
            prior = None
            for s in observed(plan):
                for event, reply in zip(s.expect.fields["events"], s.expect.fields["clocks"], strict=True):
                    pattern = event["command"]
                    self.assertEqual(pattern.fields["lsid"], {"id": Ref(session.name)})
                    self.assertIn("txnNumber", pattern.absent)
                    if prior is None:
                        self.assertIn("readConcern", pattern.absent)
                    else:
                        self.assertEqual(pattern.fields["readConcern"], {"afterClusterTime": Ref(prior.name)})
                    prior = reply["operationTime"]
                    names.add(event["name"])
        self.assertEqual(names, {"find", *model.WRITES})

    def test_no_prior_read_means_no_after_cluster_time(self):
        first, = (p for p in self.plans if len(observed(p)) == 1)
        step, = observed(first)
        self.assertEqual(step.command, "insert")
        item, = step.expect.fields["events"]
        self.assertIn("readConcern", item["command"].absent)
        self.assertNotIn("readConcern", item["command"].fields)

    def test_bulk_uses_latest_time_and_never_a_level(self):
        batch, = (s for p in self.plans for s in observed(p) if "client.causal_groups" in s.rules)
        events = batch.expect.fields["events"]
        self.assertEqual([e["name"] for e in events], ["insert", "update", "delete"])
        stamps = {f"operation{i}": Timestamp(i << 32) for i in range(1, 4)}
        for i, event in enumerate(events, 1):
            rc = event["command"].fields["readConcern"]
            correct = {"afterClusterTime": stamps[f"operation{i}"]}
            check(rc, correct, stamps)
            for bad in ({}, {**correct, "level": "local"}, {"afterClusterTime": Timestamp((i - 1) << 32)}):
                with self.assertRaises(Violation):
                    check(rc, bad, stamps)

    def test_only_the_explicitly_created_database_is_eligible_for_drop(self):
        plan, = (p for p in self.plans if any(s.command == "dropDatabase" for s in p.steps))
        seed, = (s for s in plan.steps if s.command == "create")
        drop, = (s for s in plan.steps if s.command == "dropDatabase")
        self.assertEqual(seed.request["database"], model.DISPOSABLE)
        self.assertEqual(drop.request["database"], model.DISPOSABLE)
        self.assertNotEqual(model.DISPOSABLE, model.DB)
        self.assertLess(plan.steps.index(seed), plan.steps.index(drop))
        for change in ({"database": model.DB}, {"useSession": False}):
            wrong = replace(drop, request={**drop.request, **change})
            bad = replace(plan, steps=tuple(wrong if s is drop else s for s in plan.steps))
            with self.assertRaisesRegex(ValueError, "invalid causal program"):
                contract.validate([bad], contract.rulebook(), "client")
