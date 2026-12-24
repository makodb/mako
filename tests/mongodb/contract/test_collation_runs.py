"""Independent examples for English numeric ordering, matching and multikey sorting."""

import unittest

from mongo80 import collation_runs as cases, numeric_strings as runs, stable_client
from mongo80.terms import Unsupported, same_pattern


class DigitRuns(unittest.TestCase):
    def test_manual_example_and_distinct_lexical_control(self):
        expected = ["-2.1", "-10", "1", "2", "2.1", "2.2", "2.10", "2.20", "10", "20", "20.1"]
        plan = next(cases.histories(driver=False))
        client = next(stable_client.ordinary(cases.histories(driver=True)))
        rows = plan.steps[1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([r["label"] for r in rows], expected)
        self.assertEqual(client.steps[1].expect.fields["rows"], rows)
        self.assertEqual([r["label"] for r in client.steps[10].expect.fields["rows"]], sorted(expected))
        self.assertEqual(client.steps[9].expect.fields["count"], 6)
        self.assertEqual([r["label"] for r in client.steps[4].expect.fields["rows"]], expected[::-1])

    def test_runs_split_by_separators_and_at_254_digits(self):
        self.assertLess(*runs.keys(["r2part2", "r2part10"], True))
        self.assertLess(*runs.keys(["2e2", "2e10"], True))
        self.assertLess(*runs.keys(["2e10", "3e1"], True))
        self.assertGreater(*runs.keys(["+10", "+2"], True))
        self.assertLess(*runs.keys(["+10", "+2"], False))
        self.assertLess(*runs.keys(["2" * 255, "4" * 254], True))
        self.assertGreater(*runs.keys(["2" * 254, "4" * 253], True))
        self.assertLess(*runs.keys(["1" * 254 + "2", "1" * 254 + "10"], True))
        _, chunks = runs.parse("1" * 509)
        self.assertEqual([len(str(i)) for i in chunks[0]], [254, 254, 1])

    def test_equivalent_values_retain_original_spelling_and_id_ties(self):
        self.assertEqual(len(set(runs.keys(["2", "002", "０２", "٢"], True))), 1)
        self.assertEqual(len(set(runs.keys(["2", "002"], False))), 2)
        self.assertEqual(*runs.keys(["12", "1٢"], True))
        plan = next(p for p in cases.histories(driver=False) if p.name.endswith("_decimal_digits"))
        for step in plan.steps[5:9]:
            rows = step.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["label"] for r in rows], ["2", "٢", "０２"])
        for values, enabled in ((["2", "٣"], False), (["0" * 255], True), (["two"], True),
                                (["x1", "y2"], True), (["1", "2²"], True), (["1", None], True)):
            with self.assertRaises(Unsupported):
                runs.keys(values, enabled)

    def test_array_filter_does_not_limit_sort_keys(self):
        release = next(p for p in cases.histories(driver=False) if p.name.endswith("_release"))
        def ids(i):
            rows = release.steps[i].expect.fields["cursor"].fields["firstBatch"]
            return [r["_id"] for r in rows]
        self.assertEqual(ids(5), [2, 1])
        self.assertEqual(ids(7), [2, 1])
        self.assertEqual(ids(14), [])
        bound = runs.matcher({"label": {"$lt": "35"}}, True, set())
        self.assertTrue(bound({"label": ["2", "900"]}))
        self.assertFalse(bound({"label": ["35", "100"]}))
        with self.assertRaises(Unsupported):
            bound({"label": ["35", []]})

    def test_monitored_options_on_every_eligible_call(self):
        for case in cases.samples():
            client, = stable_client.ordinary([cases.client(case)])
            for call in client.steps[1:-1]:
                self.assertIn("client.numeric_strings", call.rules)
                event, = call.expect.fields["events"]
                value = event["command"].fields["collation"]
                self.assertTrue(same_pattern(value, call.request["opts"]["collation"]))
        rejected = cases.rejected(True)
        self.assertEqual([s.expect.fields["success"] for s in rejected.steps],
                         [True, False, False, False, True, True])
