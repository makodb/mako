from dataclasses import replace
import unittest

from mongo80 import session_isolation as model
from mongo80.terms import Binary, Unsupported, Violation, check


def identity(number):
    return Binary(bytes([number]) * 6 + b"\x40\x00\x80" + bytes(7), 4)


class SessionIsolationTests(unittest.TestCase):
    def test_source_matrix(self):
        self.assertEqual(len({case.name for case in model.CASES}), 6)
        for case in model.CASES:
            with self.subTest(case=case.name):
                plan, replies = case.compile()
                self.assertEqual({s.request["api"] for s in plan.steps}, set(model.APIS))
                self.assertEqual(plan.steps[0].request["causalConsistency"], case.causal)
                commands = [e["command"] for s in plan.steps for e in s.expect.fields["events"]]
                self.assertEqual(len(commands), len(replies))
                expected = {"neither": (10, 19, 12, 19, 13),
                            "explicit": (10, 19, 25, 25, 25),
                            "implicit": (10, 19, 12, 30, 30)}[case.newer]
                self.assertEqual([c.fields["$clusterTime"] for c in commands],
                                 [model.proposed(i, 1) if i == 19 else model.cluster(i) for i in expected])
                self.assertEqual([e["$clusterTime"] for e in replies[:-1]],
                                 [model.cluster(i) for i in (11, expected[2],
                                                            30 if case.newer == "implicit" else 13, 9)])
                stored = [s.expect.fields["cluster"] for s in plan.steps if s.request["api"] == model.GET]
                self.assertEqual(stored, [None] + [model.proposed(19, 1)] * 4 +
                                 [model.cluster(25) if case.newer == "explicit" else model.proposed(19, 1)] * 3)
        with self.assertRaises(Unsupported):
            replace(model.CASES[0], newer="unknown")
        with self.assertRaises(Unsupported):
            replace(model.CASES[0], causal=1)

    def test_cross_session_gossip_and_wrong_signatures_are_rejected(self):
        plan, _ = model.Case("neither", True).compile()
        patterns = [e["command"] for s in plan.steps for e in s.expect.fields["events"]]
        bindings = {}
        for key, (time, bad) in enumerate(((model.cluster(10), model.proposed(19, 1)),
                                            (model.proposed(19, 1), model.proposed(19, 2)),
                                            (model.cluster(12), model.proposed(19, 1)),
                                            (model.proposed(19, 1), model.cluster(13))), 1):
            read = {"find": model.COLL, "filter": {"_id": key}, "lsid": {"id": identity(key % 2)},
                    "$clusterTime": time}
            for changes in ({"$clusterTime": bad}, {"readConcern": {}}):
                with self.assertRaises(Violation):
                    check(patterns[key - 1], {**read, **changes}, bindings)
            if key != 1:
                with self.assertRaises(Violation):
                    check(patterns[key - 1], {**read, "lsid": {"id": identity(1 - key % 2)}}, bindings)
            check(patterns[key - 1], read, bindings)
        ending = {"$clusterTime": model.cluster(13)}
        for order in ((0, 1), (1, 0)):
            check(patterns[-1], {**ending, "endSessions": [{"id": identity(i)} for i in order]}, bindings)
        for order in ((0, 0), (0,), (0, 2)):
            with self.assertRaises(Violation):
                check(patterns[-1], {**ending, "endSessions": [{"id": identity(i)} for i in order]}, bindings)
