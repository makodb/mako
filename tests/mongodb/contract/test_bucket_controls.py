"""Check exact bucket composition, scaling, and one-pair-at-a-time probes."""

from dataclasses import replace
import unittest

import run
from mongo80 import aggregation, bucket_cases as cases, stable_client
from mongo80.terms import Bag, Number, Unsupported, Violation, check, same_pattern


def result(step):
    if "rows" in step.expect.fields:
        return step.expect.fields["rows"]
    return step.expect.fields["cursor"].fields["firstBatch"]


class ControlTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.control_histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.control_histories(driver=True)))

    def test_scaled_and_projected_members_are_the_same_exact_ordered_lists(self):
        n = len(cases.SERIES)
        self.assertEqual((len(self.raw), len(self.client)), (2 * n + 1, 2 * n + 1))
        for i, name in enumerate(cases.SERIES):
            for index in (1, 2):
                members, scaled = (self.raw[k].steps[index] for k in (i, i + n))
                self.assertIn("bucket.members", members.rules)
                self.assertIn("bucket.scaled", scaled.rules)
                self.assertEqual(members.request["pipeline"], scaled.request["pipeline"] + [{"$unset": "_id"}])
                self.assertEqual(scaled.request["pipeline"][-1]["$bucketAuto"]["granularity"], name)
                self.assertIsInstance(result(members), Bag)
                self.assertIsInstance(result(scaled), Bag)
                expected = []
                for item in result(scaled).members:
                    low, high = (item["_id"][key] for key in ("min", "max"))
                    for bound in (low, high):
                        self.assertIs(type(bound), Number)
                        self.assertIs(type(bound.value), int)
                    ids = [k for k, v in enumerate(cases.INTERIOR) if low.value <= round(v * 10000) < high.value]
                    self.assertTrue(ids)
                    row = {"members": ids[::-1], "count": len(ids)}
                    self.assertEqual(item, {"_id": item["_id"], **row})
                    expected.append(row)
                check(result(members), expected[::-1], {})

    def test_one_independent_midpoint_per_nominal_interval(self):
        plan = self.raw[-1]
        self.assertEqual(len(plan.steps), 82)
        keys = [d["v"] for d in plan.steps[0].request["documents"]]
        edges = [10 * k for k in cases.SERIES["R80"]] + [10000]
        self.assertEqual((edges[30:33], edges[79:]), ([2360, 2430, 2500], [9750, 10000]))
        for i, step in enumerate(plan.steps[1:-1]):
            self.assertEqual(step.request["pipeline"], [{"$match": {"_id": i}}, cases.auto(1, granularity="R80")])
            self.assertIn("bucket.neighbors", step.rules)
            a, b = edges[i:i + 2]
            self.assertEqual(2 * keys[i], a + b)
            check(result(step), [{"_id": {"min": a, "max": b}, "count": 1}], {})

    def test_additional_column_and_its_two_decade_transitions(self):
        extra = cases.R80_ADDITIONS
        self.assertEqual(len(extra), 40)
        self.assertEqual(extra[0], 103)
        self.assertEqual(extra[-1], 975)
        self.assertEqual(tuple(sorted((*extra, *cases.SERIES["R40"]))), cases.SERIES["R80"])
        wire, client = self.raw[-1], self.client[-1]
        edges = [975, *(k * 10 for k in extra), 10300]
        for row, step, call in zip(wire.steps[0].request["documents"], wire.steps[1:-1],
                                    client.steps[1:-1], strict=True):
            low = max(edge for edge in edges if edge < row["v"])
            high = min(edge for edge in edges if edge > row["v"])
            reply = [{"_id": {"min": low, "max": high}, "count": 1}]
            self.assertEqual(step.review.rule, "bucket.additions_neighbors")
            self.assertEqual(call.review.rule, "client.bucket_additions_neighbors")
            alternative = result(step.review)
            check(alternative, reply, {})
            self.assertTrue(same_pattern(alternative, result(call.review)))
            original, = call.expect.fields["events"]
            compared, = call.review.expect.fields["events"]
            self.assertTrue(same_pattern(original["command"].fields, compared["command"].fields))
            # The ordinary client has a separate API omission obligation.
            self.assertEqual(original["command"].absent, compared["command"].absent + stable_client.API_KEYS)
            self.assertEqual({**original, "command": compared["command"]}, compared)
            with self.assertRaises(Violation):
                check(result(step), reply, {})
            for other in ({"min": low - 1, "max": high}, {"min": low, "max": high + 1}):
                with self.assertRaises(Violation):
                    check(alternative, [{"_id": other, "count": 1}], {})

    def test_ordered_addition_controls_check_both_scales(self):
        runs = (self.raw, list(cases.precision_histories(driver=False)))
        clients = (self.client, list(stable_client.ordinary(cases.precision_histories(driver=True))))
        for raw, driver in zip(runs, clients, strict=True):
            changed = 0
            for plan, client in zip(raw, driver, strict=True):
                for wire, call in zip(plan.steps[1:-1], client.steps[1:-1], strict=True):
                    if "neighbors" in plan.name:
                        continue
                    if not plan.name.endswith("_R80") or "members" in plan.name:
                        if "precision" in plan.name:
                            self.assertEqual(wire.review.rule, "bucket.integer_scale")
                            self.assertEqual(call.review.rule, "client.bucket_integer_scale")
                        else:
                            self.assertIsNone(wire.review)
                        continue
                    changed += 1
                    prediction = result(wire.review)
                    self.assertTrue(same_pattern(prediction, result(call.review)))
                    count = wire.request["pipeline"][-1]["$bucketAuto"]["buckets"]
                    edges = ([243, 1030, 1850, 8250, 9250] if count == 4 else
                             [243, 307, 1280, 1850, 4370, 8750, 9250])
                    expected = []
                    for low, high in zip(edges, edges[1:]):
                        ids = [i for i, v in enumerate(cases.INTERIOR) if low <= round(1000 * v) < high]
                        a, b = ((low * 10, high * 10) if "scaled" in plan.name else (low / 1000, high / 1000))
                        expected.append({"_id": {"min": a, "max": b}, "members": ids[::-1], "count": len(ids)})
                    check(prediction, expected[::-1], {})
                    with self.assertRaises(Violation):
                        check(result(wire), expected, {})
                    expected[0]["members"].reverse()
                    with self.assertRaises(Violation):
                        check(prediction, expected, {})
            self.assertEqual(changed, 2)

    def test_monitoring_and_read_only_recovery(self):
        for plan, client in zip(self.raw, self.client, strict=True):
            for a, b in zip(plan.steps[1:-1], client.steps[1:-1], strict=True):
                self.assertEqual(a.request["pipeline"], b.request["pipeline"])
                self.assertEqual(result(a), result(b))
                kind, = (s.split(".")[1] for s in a.rules if s in {
                    "bucket.neighbors", "bucket.members", "bucket.scaled"})
                self.assertIn("client.bucket_" + kind, b.rules)
        for plans in (self.raw, self.client):
            for plan in (plans[0], plans[12], plans[-1]):
                self.assertFalse(run.independent_tail(plan, 1))
                self.assertTrue(run.independent_tail(plan, len(plan.steps) - 1))
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 2))

    def test_symbolic_edges_cannot_enter_other_stages(self):
        docs = cases.records(*cases.INTERIOR)
        stage = cases.auto(4, granularity="R80")
        for op in ({"$sort": {"_id": 1}}, {"$unset": "_id.min"}, {"$project": {"v": "$_id.max"}},
                   {"$match": {"count": 3}}, {"$unset": "count"}):
            with self.assertRaisesRegex(Unsupported, "automatic bounds"):
                aggregation.pipeline(docs, [stage, op], set())
        pipeline = [stage, {"$unset": "_id"}, {"$count": "groups"}]
        self.assertEqual(aggregation.pipeline(docs, pipeline, set()), [{"groups": 4}])
