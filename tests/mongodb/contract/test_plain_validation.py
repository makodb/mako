from dataclasses import replace
import unittest
from unittest.mock import patch

import helper_target
from mongo80 import plain_validation as model
from mongo80.terms import Violation, check
import sources


class PlainValidationTests(unittest.TestCase):
    def test_pinned_inputs_record_positions_only(self):
        rows = sources.rows("plain_inputs")
        self.assertEqual([r["field"] for r in rows], list(model.FIELDS))
        for row in rows:
            options = model.options(row["field"])
            self.assertEqual(row["offset"], 4)
            self.assertEqual(options[row["field"]].index("\0"), row["offset"])
            self.assertEqual(sum(value.count("\0") for value in options.values()), 1)
            self.assertEqual(set(row), {"source", "first", "last", "field", "case", "offset"})

    def test_precise_rejection_and_positive_control(self):
        actual = {"rejected": True, "diagnostic": True, "acceptedControl": True, "connected": False,
                  "ping": True, "events": [{"databaseName": "admin", "command": {"ping": 1}}]}
        for plan in model.histories():
            step, = plan.steps
            check(step.expect, actual, {})
            for k in ("rejected", "diagnostic", "acceptedControl", "connected", "ping"):
                with self.assertRaises(Violation):
                    check(step.expect, {**actual, k: not actual[k]}, {})
            changed = replace(step, request={**step.request, "connect": True})
            with patch.object(helper_target, "plain_validation") as start, self.assertRaises(ValueError):
                helper_target.observe(23, replace(plan, steps=(changed,)))
            start.assert_not_called()
