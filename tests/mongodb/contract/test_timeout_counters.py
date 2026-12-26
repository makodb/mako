"""A timeout's origin is independent of the numeric size of the budget."""

import unittest

from mongo80 import timeout_counters as model
from mongo80.terms import Long, Unsupported, Violation, check


class DeadlineCounters(unittest.TestCase):
    def test_channel_and_deadlines(self):
        for name in model.NAMES:
            program = model.program(name)
            pos = next(i for i, s in enumerate(program.steps) if s.command == "serverStatus")
            tail = program.steps[pos:]
            counts = [step for step in tail if step.command == "serverStatus"]
            self.assertEqual(len(counts), 8)
            self.assertTrue(all("clientSlot" not in step.request for step in counts))
            reads = [step for step in tail if step.command == name]
            self.assertTrue(all(step.request["clientSlot"] == 1 for step in reads))
            self.assertEqual([s.request["command"].get("maxTimeMS") for s in reads],
                             [None, 0, 1, 2, 50000, None, None])
            self.assertEqual([s.expect.fields["success"] for s in reads],
                             [False, True, False, False, True, False, True])
            self.assertEqual(reads[-1].request, reads[0].request)
            self.assertEqual(tail[-3].request["command"]["setClusterParameter"]["defaultMaxTimeMS"],
                             {"readOperations": 0})
            self.assertEqual([step.expect.fields["reply"] for step in counts],
                             [model.metrics(0, 0, first=True),
                              *(model.metrics(a, b) for a, b in
                                [(1, 0), (1, 0), (1, 1), (1, 2), (1, 2), (2, 2), (2, 2)])])
        with self.assertRaises(Unsupported):
            model.program("ping")

    def test_independent_baselines(self):
        def status(a, b):
            return {"ok": 1.0, "metrics": {"operation": {model.DEFAULT: Long(a), model.EXPLICIT: Long(b)}}}

        env = {}
        check(model.metrics(0, 0, first=True), status(9, 3), env)
        check(model.metrics(1, 0), status(10, 3), env)
        equal_to_default = model.metrics(1, 1)
        check(equal_to_default, status(10, 4), env)
        for wrong in (status(11, 3), status(10, 3), status(11, 4), status(10, 5)):
            with self.assertRaises(Violation):
                check(equal_to_default, wrong, env)
