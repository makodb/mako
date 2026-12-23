from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import primary_catchup as model, replica, voters
from mongo80.terms import Long, Violation, check
import run
import voter_target


class AbortingCatchup(unittest.TestCase):
    def test_exact_placement_of_prerequisites(self):
        setup, history = group = run.selected(model.SUITE, None)
        self.assertEqual([setup, history], [voters.bootstrap(), model.history()])
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertTrue(voter_target.catchup_selection(group))
        self.assertFalse(voter_target.catchup_selection([setup, voters.abort_idle()]))
        self.assertNotIn(history, contract.compile_plans("all"))
        controlled = [(i, step) for i, step in enumerate(history.steps) if type(step) is model.Controlled]
        self.assertEqual([i for i, _ in controlled], [3, 6, 10, 17])
        self.assertEqual([c.via for _, step in controlled for c in step.before],
                         ["right", "right", "left", "left", "left", "left", "right"])
        self.assertEqual([history.steps[i].request["writeConcern"]["w"] for i in (0, 3, 6, 17)], [3, 2, 1, 3])
        with self.assertRaises(ValueError):
            voter_target.Group("durable", None, None, catchup=True)
        rules = contract.rulebook()
        for index, step in controlled:
            steps = list(history.steps)
            steps[index] = replace(step, before=())
            forged = replace(history, steps=tuple(steps))
            with self.assertRaisesRegex(ValueError, "three-voter schedule"):
                contract.validate([forged], rules)
            with self.assertRaises(ValueError):
                voter_target.catchup_selection([setup, forged])
            with patch("wire.connect") as dial, self.assertRaises(ValueError):
                voter_target.Group("mongodb", None, None).transition(step)
            dial.assert_not_called()

    def test_only_explicit_abort_increments_its_counter(self):
        env = {}
        counts = {key: Long(i) for i, key in enumerate(("numCatchUps", *model.REASONS))}
        check(model.metrics("before").expect, {"ok": 1, "electionMetrics": counts}, env)
        counts["numCatchUps"] = Long(1)
        check(model.metrics("during").expect, {"ok": 1, "electionMetrics": counts}, env)
        counts[model.ABORT] = Long(8)
        target = model.metrics("after").expect
        check(target, {"ok": 1, "electionMetrics": counts}, env)
        for key in counts:
            with self.assertRaises(Violation):
                check(target, {"ok": 1, "electionMetrics": {**counts, key: Long(99)}}, env)
        with self.assertRaises(Violation):
            check(target, {"ok": 1, "electionMetrics": {**counts, model.ABORT: 8}}, env)
