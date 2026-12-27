"""A quiescent draw spans wire batches and one C cursor, with no seed."""

from dataclasses import replace
from itertools import permutations
import unittest

import contract
from mongo80 import sampling_cases as cases, stable_client
from mongo80.client import Client
from mongo80.model import Model
from mongo80.terms import Bind, Kind, Long, Sample, SamplePage, Unsupported, Violation, check


def batch(step):
    body = step.expect.fields["cursor"].fields
    return body["firstBatch" if step.command == "aggregate" else "nextBatch"]


class SampleBatchTests(unittest.TestCase):
    def test_every_valid_order_across_an_empty_initial_batch_and_two_pages(self):
        draw = Sample(cases.population()[:4], 3)
        for rows in permutations(draw.population, 3):
            env = {}
            check(SamplePage("a", draw, 0, 0), [], env)
            check(SamplePage("a", draw, 0, 2), list(rows[:2]), env)
            check(SamplePage("a", draw, 2, 1), list(rows[2:]), env)

    def test_a_rejected_page_has_no_effect_on_cursor_membership(self):
        draw = Sample(cases.population(), 5)
        a, b, c, d, e = draw.population[:5]
        env = {}
        first, second = SamplePage("a", draw, 0, 2), SamplePage("a", draw, 2, 2)
        with self.assertRaises(Violation):
            check(second, [a, b], env)
        check(first, [a, b], env)
        before = dict(env)
        for wrong in ([c, a], [c, c], [c], [c, d, e], [c, {**d, "data": []}], [c, {**d, "_id": Long(3)}]):
            with self.assertRaises(Violation):
                check(second, wrong, env)
            self.assertEqual(before, env)
        check(second, [c, d], env)
        with self.assertRaises(Violation):
            check(second, [d, e], env)
        check(SamplePage("a", draw, 4, 1), [e], env)
        self.assertTrue(all(type(k) is tuple and all(type(i) is int for i in v) for k, v in env.items()))

    def test_two_live_cursors_can_have_identical_draws(self):
        steps = cases.interleaved().steps[1:-1]
        pages = list(map(batch, steps))
        self.assertEqual([p.size for p in pages], [0, 2, 2, 2, 2, 1, 1])
        self.assertEqual([p.offset for p in pages], [0, 0, 0, 2, 2, 4, 4])
        self.assertNotEqual(pages[0].label, pages[1].label)
        env = {}
        for i, p in enumerate(pages):
            self.assertEqual(p.label, pages[i % 2].label)
            check(p, cases.population()[p.offset:p.offset + p.size], env)
        self.assertEqual(len(env), 2)

    def test_invalid_batch_terms_and_altered_schedules(self):
        rows = cases.population()
        for count, offset, size in ((None, 0, 1), (0, 0, 0), (3, -1, 1), (3, 1, 0), (3, 1, 3), (3, 0, True)):
            with self.assertRaises(Unsupported):
                SamplePage("a", Sample(rows, count), offset, size)
        for inputs in (cases.samples(1001), [{"_id": 2**31}], [{"_id": True}]):
            with self.assertRaises(Unsupported):
                Sample(inputs, 1)
        bad = Sample([{**rows[0], "data": Bind("drawing", Kind.INTEGER)}], 1)
        with self.assertRaisesRegex(ValueError, "ground"):
            list(contract.handles(SamplePage("a", bad, 0, 1)))
        h = cases.interleaved()
        mutated = replace(h, steps=(*h.steps[:3], *h.steps[4:]))
        with self.assertRaisesRegex(ValueError, "invalid sample batch"):
            contract.validate([mutated], contract.rulebook())

    def test_batch_lengths_and_monitored_getmore_counts(self):
        wire = {h.name: h for h in cases.histories()}
        driver = {h.name.removeprefix("driver-"): h for h in stable_client.ordinary(cases.clients())}
        for name, rows, stages, size in cases.batches():
            pages = list(map(batch, wire[name].steps[1:-1]))
            result = driver[name].steps[1].expect.fields
            count = result["rows"].count
            self.assertEqual([p.offset for p in pages], list(range(0, count, size)))
            self.assertEqual(sum(p.size for p in pages), count)
            self.assertEqual([p.members for p in pages], [result["rows"]] * len(pages))
            events = result["events"]
            self.assertEqual([e["name"] for e in events], ["aggregate"] + ["getMore"] * (len(pages) - 1))
            for event in events[1:]:
                self.assertEqual(event["command"].fields["batchSize"], Long(size))
            self.assertEqual(wire[name].steps[-1].command, "find")
            self.assertEqual(driver[name].steps[-1].command, "find")

    def test_ambiguous_final_batch_and_variable_count_are_excluded(self):
        c = Client("choose")
        c.insert(cases.population(), many=True)
        for stage in (cases.draw(4), cases.rate(.5)):
            with self.assertRaises(Unsupported):
                c.aggregate([stage], batchSize=2)
            m = Model("choose", "source")
            m.issue({"insert": "source", "documents": cases.population()})
            with self.assertRaises(Unsupported):
                more = m.issue({"aggregate": "source", "pipeline": [stage], "cursor": {"batchSize": 2}})
                m.issue({"getMore": more, "collection": "source", "batchSize": 2})
