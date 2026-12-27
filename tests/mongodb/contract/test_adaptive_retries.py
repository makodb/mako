from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import adaptive_retries as model, server_faults
from mongo80.terms import Bind, Ref, Violation, check


class AdaptiveRetries(unittest.TestCase):
    def test_exact_uri_and_native_profiles(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans("adaptive-retries"))
        self.assertEqual(run.selected("adaptive-retries", None), [server_faults.bootstrap(), *plans])
        for plan, suffix in zip(plans, ("", "", "&maxAdaptiveRetries=1", "&maxAdaptiveRetries=0"), strict=True):
            uri = driver.connection_string(26721, plan, None)
            self.assertEqual("maxAdaptiveRetries=" in uri, bool(suffix))
            if suffix:
                self.assertIn(suffix, uri)
            with self.assertRaises(ValueError):
                driver.connection_string(26721, replace(plan, position=9), None)

    def test_native_counters_and_paired_errors(self):
        for plan, count in zip(model.histories(), (3, 3, 2, 1), strict=True):
            arm, stop = (s for s in plan.steps if s.request.get("failPointControl"))
            self.assertEqual(arm.request["command"]["mode"], "alwaysOn")
            self.assertEqual(stop.request["command"]["mode"], "off")
            observed = [s for s in plan.steps if s.request.get("observeAttempts")]
            self.assertEqual(len(observed), 2 if plan.index == 1 else 1)
            self.assertEqual(stop.expect.fields["reply"].fields["count"].delta, count * len(observed))
            for call in observed:
                events = call.expect.fields["events"]
                attempts = call.expect.fields["attemptEvents"]
                self.assertEqual(len(events), count)
                self.assertEqual([a["phase"] for a in attempts], ["started", "failed"] * count)
                for start, end in zip(attempts[::2], attempts[1::2], strict=True):
                    self.assertEqual(start["requestId"].name, end["requestId"].name)
                    labels = end["failure"].fields["errorLabels"]
                    for missing in ([], [model.LABELS[0]], [model.LABELS[1]]):
                        with self.assertRaises(Violation):
                            check(labels, missing, {}, "errorLabels")
                if plan.index == 1:
                    self.assertEqual(call.request["document"], {"a": 1})
                    for key in ("_id", "txnNumber"):
                        docs = [e["command"].fields for e in events]
                        if key == "_id":
                            docs = [d["documents"][0].fields for d in docs]
                        self.assertIsInstance(docs[0][key], Bind)
                        self.assertTrue(all(isinstance(d[key], Ref) and d[key].name == docs[0][key].name
                                            for d in docs[1:]))
            self.assertEqual(plan.steps[-1].command, "find")
            self.assertEqual(plan.steps[-1].expect.fields["rows"], [])
