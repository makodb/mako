import unittest
from dataclasses import replace

import contract
import driver
from mongo80 import setter_mapping as s
from mongo80.terms import Long, Unsupported, Violation, check


class SetterMapping(unittest.TestCase):
    def test_signed_mapping_is_independent_of_the_unsigned_setter(self):
        self.assertEqual(s.mapped(0, 0), {})
        self.assertEqual(s.mapped(0, -4), {"batchSize": 4, "singleBatch": True})
        self.assertEqual(s.mapped(3, -2), {"batchSize": 3, "limit": 3, "singleBatch": True})
        self.assertEqual(s.mapped(-3, -2), s.mapped(-3, 0))
        self.assertEqual(s.mapped(-3, 2), s.mapped(3, -2))
        for case in [(True, 1), (-(2**63), 1), (0, -(2**31))]:
            with self.assertRaises(Unsupported):
                s.mapped(*case)
        with self.assertRaises(Unsupported):
            s.setters(0, -4)
        self.assertEqual(s.setters(None, None), {})
        self.assertEqual(s.setters(0, 0), {"limit": 0, "batchSize": 0})
        self.assertEqual(s.setters(-4, 1), {"limit": 4, "batchSize": 1, "singleBatch": True})

    def test_separate_predictions_for_the_first_advance(self):
        agreement = []
        for case, plan in zip(s.CASES, s.histories(), strict=True):
            step, = [x for x in plan.steps if s.COMMAND in x.rules]
            self.assertTrue(step.request["observeServerReplies"])
            self.assertEqual(step.review.rule, s.MAPPING)
            primary = step.expect.fields
            other = step.review.expect.fields
            if primary == other:
                agreement.append(case)
            for result in (primary, other):
                for event in result["events"]:
                    self.assertIn("maxTimeMS", event["command"].absent)
            if case == (-4, 1):
                for result, n in ((primary, 1), (other, 4)):
                    batch = result["serverReplies"][0]["reply"].fields["cursor"].fields["firstBatch"]
                    self.assertEqual([d["_id"] for d in batch], list(range(1, n + 1)))
        self.assertEqual(agreement, [(None, None), (4, None), (-4, 4)])

    def test_initial_zero_refresh_is_bound_and_requires_the_complete_plan(self):
        plan = next(p for p in s.histories() if p.name.endswith("absent_0"))
        step, = [x for x in plan.steps if s.COMMAND in x.rules]
        first, more = step.expect.fields["serverReplies"]
        self.assertEqual(len(step.review.expect.fields["events"]), 1)
        header = first["reply"].fields["cursor"].fields
        self.assertEqual(header["firstBatch"], [])
        self.assertEqual(more["reply"].fields["cursor"].fields["id"], Long(0))
        command = step.expect.fields["events"][1]["command"]
        env = {}
        check(header["id"], Long(99), env)
        observed = {"collection": command.fields["collection"], "getMore": Long(99)}
        check(command, observed, env)
        for change in ({"getMore": Long(98)}, {"maxTimeMS": 0}, {"batchSize": Long(0)}):
            with self.assertRaises(Violation):
                check(command, {**observed, **change}, env)
        shortened = replace(plan, steps=plan.steps[:-1])
        with self.assertRaisesRegex(ValueError, "invalid cursor setter"):
            contract.validate([shortened], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "unregistered cursor setter"):
            driver.connection_string(27017, shortened, None)
