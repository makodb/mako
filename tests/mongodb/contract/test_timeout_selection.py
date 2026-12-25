from dataclasses import replace
import unittest
from unittest.mock import patch

import handshake_target
from mongo80 import timeout_prose as model
import sources
import timeout_target


class SelectionDeadlineTests(unittest.TestCase):
    def test_exact_uris(self):
        rows = sources.rows("timeout_selection")
        self.assertEqual(len(rows), 4)
        for plan, row in zip(model.selection(), rows, strict=True):
            self.assertEqual(plan.steps[0].request["invalidURI"], row["uri"])
        self.assertNotIn("timeoutMS=", rows[0]["uri"])
        self.assertIn("timeoutMS=0&", rows[-1]["uri"])

    def test_failed_deadline_is_kept_separate(self):
        p = model.selection()[0]
        verdict = [(p.name, 1, p.steps[0])]
        actual = {"elapsedUS": 15000, "serverSelectionTimeout": True, "controlPing": True,
                  "localNameError": True, "pingStarts": 0}
        valid = {"history": p.name, "sample": actual}
        check = timeout_target.selection_summary
        self.assertEqual(check([valid], [p], verdict), [valid])
        for change in ({"elapsedUS": 15001}, {"serverSelectionTimeout": False}, {"localNameError": False},
                       {"pingStarts": 1}, {"controlPing": False}):
            bad = {"history": p.name, "sample": {**actual, **change}}
            self.assertEqual(check([bad], [p], []), [bad])
            with self.assertRaises(ValueError):
                check([bad], [p], verdict)
        with self.assertRaises(ValueError):
            check([], [p], verdict)

    def test_unregistered_uri_cannot_reach_the_child(self):
        p = model.selection()[0]
        step, = p.steps
        changed = replace(step, request={**step.request, "invalidURI": "mongodb://invalid/"})
        with patch("handshake_target._isolated") as launch, self.assertRaises(ValueError):
            handshake_target.observe(12, replace(p, steps=(changed,)))
        launch.assert_not_called()
