from dataclasses import replace
import unittest

import contract
from mongo80 import analysis_orphans as model, owners, routing
from mongo80.terms import Long, Violation, check
import run


def metrics(plan):
    return [s.expect.fields["keyCharacteristics"] for s in plan.steps if s.command == "analyzeShardKey"]


class AnalysisOrphans(unittest.TestCase):
    def test_two_donors_and_independent_deletion_settings(self):
        plans = model.histories()
        self.assertEqual(len(plans), 8)
        self.assertEqual(len({p.name for p in plans}), 8)
        schedule = list(run.deployments([owners.bootstrap(), *plans]))
        self.assertEqual([group for _, group in schedule], [[owners.bootstrap(), p] for p in plans])
        for plan in plans:
            owner, mode = plan.name.split("_")[-2:]
            moves = [s.request for s in plan.steps if s.command == "moveChunk"]
            first, left, right = moves
            self.assertEqual([r["find"]["_id"] for r in moves], [0, -5, 5])
            self.assertTrue(first["_waitForDelete"])
            self.assertEqual(left["to"], first["to"])
            self.assertEqual(right["to"], owner)
            self.assertNotEqual(left["to"], owner)
            self.assertEqual(mode, "".join(str(int(r.get("_waitForDelete", False))) for r in moves[1:]))
            n = int(mode[0] == "0")
            m = n + 2 * int(mode[1] == "0")
            self.assertEqual([p.fields["numOrphanDocs"] for p in metrics(plan)], [0, n, m])
            self.assertEqual([p.fields["numDocsTotal"] for p in metrics(plan)], [5, 5 + n, 5 + m])
            self.assertEqual(sum("orphan.note" in s.rules for s in plan.steps), int(m == 3))
            self.assertEqual(sum("orphan.logical" in s.rules for s in plan.steps), 3)
            self.assertEqual(sum("distribution.physical" in s.rules for s in plan.steps), 6)
            delays = [s for s in plan.steps if s.command == "getParameter"]
            self.assertEqual([(type(s) is owners.DataStep, s.on_member) for s in delays],
                             [(False, True), (True, False)])

    def test_both_donors_require_exact_typed_frequencies_and_note(self):
        pattern = metrics(model.history(routing.SHARD, False, False))[-1]
        ordered = (-50, 100, 50, 0, -100)
        top = [{"value": {"code": k}, "frequency": Long(2 if i < 3 else 1)} for i, k in enumerate(ordered)]
        data = {"numDocsTotal": Long(8), "numDocsSampled": Long(8), "numOrphanDocs": Long(3),
                "numDistinctValues": Long(5), "avgDocSizeBytes": Long(24), "isUnique": False,
                "monotonicity": {"type": "unknown"}, "mostCommonValues": top}
        self.assertRaises(Violation, check, pattern, data, {})
        data["note"] = "warning"
        check(pattern, data, {})
        check(pattern, {**data, "mostCommonValues": [top[1], top[2], top[0], top[4], top[3]]}, {})
        for key, value in (("numDocsSampled", Long(5)), ("numOrphanDocs", 3), ("numDistinctValues", Long(8)),
                           ("numOrphanDocs", Long(0)), ("note", ""), ("note", False),
                           ("mostCommonValues", [top[3], *top[:3], top[4]]),
                           ("mostCommonValues", [*top[:4], top[3]]),
                           ("mostCommonValues", [{**top[0], "frequency": Long(1)}, *top[1:]])):
            with self.subTest(key=key), self.assertRaises(Violation):
                check(pattern, {**data, key: value}, {})

    def test_correlation_is_typed_bounded_and_conditional(self):
        pattern = metrics(model.history(owners.SHARD, True, True))[0].fields["monotonicity"]
        field = "recordIdCorrelationCoefficient"
        check(pattern, {"type": "unknown"}, {})
        for state in ("monotonic", "not monotonic"):
            for n in (-1.0, 0.0, 1.0):
                check(pattern, {"type": state, field: n}, {})
            self.assertRaises(Violation, check, pattern, {"type": state}, {})
            for n in (-1.01, 1.01, True, 1, Long(-1), float("nan"), float("inf")):
                self.assertRaises(Violation, check, pattern, {"type": state, field: n}, {})

    def test_reject_unobserved_donor_or_different_move(self):
        plan = model.history(owners.SHARD, False, False)
        book = contract.rulebook()
        rules = {r: book[r] for s in plan.steps for r in s.rules}
        contract.validate([plan], rules)
        delay = next(s for s in plan.steps if s.command == "getParameter" and type(s) is owners.DataStep)
        last = [s for s in plan.steps if s.command == "moveChunk"][-1]
        for before, after in ((delay, None), (last, replace(last, request={**last.request, "_waitForDelete": True}))):
            changed = tuple(after if s is before else s for s in plan.steps if s is not before or after)
            with self.assertRaisesRegex(ValueError, "invalid collection method history"):
                contract.validate([replace(plan, steps=changed)], rules)
