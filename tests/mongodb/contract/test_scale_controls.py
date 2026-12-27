"""The scale windows cover each interval once with distinct ordered members."""

from collections import Counter
from dataclasses import replace
import math
import unittest

import run
from mongo80 import scale_controls as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


class ScaleControls(unittest.TestCase):
    def test_intervals_members_and_both_sources(self):
        found = Counter()
        wire = cases.histories()
        clients = stable_client.ordinary(cases.clients())
        for args, raw, driver in zip(cases.windows(), wire, clients, strict=True):
            label, name, cuts = args
            seed, aggregate, read = raw.steps
            self.assertIn(label, raw.name)
            self.assertIn(label, driver.name)
            self.assertEqual(read.command, "find")
            self.assertEqual(read.request["sort"], {"_id": 1})
            inputs = seed.request["documents"]
            self.assertEqual(len(inputs), 2 * (len(cuts) - 1))
            self.assertLessEqual(len(inputs), 64)
            self.assertEqual(aggregate.request["pipeline"], driver.steps[1].request["pipeline"])
            self.assertEqual(aggregate.request["pipeline"][0], {"$sort": {"_id": -1}})
            primary = aggregate.expect.fields["cursor"].fields["firstBatch"]
            exact = aggregate.review.expect.fields["cursor"].fields["firstBatch"]
            call = driver.steps[1]
            self.assertTrue(same_pattern(primary, call.expect.fields["rows"]))
            self.assertTrue(same_pattern(exact, call.review.expect.fields["rows"]))
            self.assertEqual(call.expect.fields["events"], call.review.expect.fields["events"])
            self.assertEqual(primary.cuts, cuts)
            sample = []
            for j, (a, b) in enumerate(zip(cuts, cuts[1:])):
                found[name, a, b] += 1
                members = [r["_id"] for r in inputs if a / 1000 < r["v"] < b / 1000]
                self.assertEqual(members, [2 * j, 2 * j + 1])
                self.assertEqual(list(primary.groups[j]), members[::-1])
                example = exact.members[j]
                low, high = (example["_id"][k].value for k in ("min", "max"))
                sample.append({"_id": {"min": low, "max": high}, "members": members[::-1], "count": 2})
            for predicate in (primary, exact):
                check(predicate, sample[::-1], {})
                with self.assertRaises(Violation):
                    check(predicate, [{**sample[0], "members": [0, 1]}, *sample[1:]], {})
            sample[0]["_id"]["min"] = math.nextafter(sample[0]["_id"]["min"], math.inf)
            check(primary, sample, {})
            with self.assertRaises(Violation):
                check(exact, sample, {})
        expected = {}
        for name, members in cases.SERIES.items():
            if name == "R80":
                continue
            for scale in (1, 10):
                ends = [k * scale for k in members] + [1000 * scale]
                expected.update({(name, a, b): 1 for a, b in zip(ends, ends[1:])})
        self.assertEqual(len(expected), 912)
        self.assertEqual(found, expected)

    def test_only_registered_aggregate_has_an_independent_read(self):
        for plan in (next(cases.histories()), next(stable_client.ordinary(cases.clients()))):
            self.assertFalse(run.independent_tail(plan, 1))
            self.assertTrue(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:2] + plan.steps[:1]), 2))
