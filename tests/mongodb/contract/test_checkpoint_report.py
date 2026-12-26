from collections import Counter
from copy import deepcopy
from pathlib import Path
import subprocess
import sys
import unittest

import checkpoint_report as view


class CheckpointTests(unittest.TestCase):
    def test_option_resolution_from_import_without_spec_on_pythonpath(self):
        subprocess.run([sys.executable, "-I", "-B", "-c",
                        "import sys; sys.path.insert(0, sys.argv[1]); import checkpoint_report as view; "
                        "assert view.option_report.cells([]) == {}", str(Path(__file__).resolve().parent)],
                       check=True)

    def test_gap_totals_preserve_partial_credit(self):
        registry = {"a": {"layer": "wire"}, "b": {"layer": "wire"}, "c": {"layer": "client"}}
        missing = dict(planned=2, passed=1, channels={"steps": 1}, profiles={"standalone": 1})
        data = dict(registered=3, scheduled=3, unscheduled=[], allSites=1, withCredit=2,
                    gaps={"b": missing, "c": {**missing, "passed": 0, "planned": 1}},
                    layers={"wire": {"all": 1, "some": 1}, "client": {"none": 1}})
        _, counts = view.rule_counts(data, registry)
        self.assertEqual(counts, {"all": 1, "some": 1, "none": 1})
        for key in ("profiles", "channels"):
            bad = deepcopy(data)
            bad["gaps"]["b"][key] = {"invalid": 3}
            with self.assertRaisesRegex(ValueError, "deficit"):
                view.rule_counts(bad, registry)
        for change in ({"withCredit": 1}, {"allSites": 3}, {"unscheduled": ["b"]}):
            with self.assertRaises(ValueError):
                view.rule_counts({**data, **change}, registry)

    def test_separate_first_and_later_differences_even_across_topics(self):
        row = dict(suite="a", history="trial", step=1, channel="step")
        index = {"counts": {"failedSteps": 3}, "topics": {
            "first": [{**row, "comparison": {"matched": True}}, {"channel": "call"}],
            "second": [{**row, "earlierFailure": 1, "step": 2}, {**row, "suite": "b", "comparison": {"matched": False}}]}}
        counts, topics = view.first_differences(index)
        self.assertEqual(counts, {("first", "second"): 1, ("first", "neither"): 1, ("later", "single"): 1})
        self.assertEqual(topics["second"], Counter(neither=1))
        index["topics"]["first"].append(row)
        with self.assertRaisesRegex(ValueError, "duplicate first"):
            view.first_differences(index)

    def test_option_paths_never_receive_double_credit(self):
        hit = {"passed": 1}
        miss = {"passed": 0}
        rows = [dict(typePair=hit, valuePair=hit), dict(exitPair=hit), dict(forwardedPair=hit),
                dict(bsonTypes={"null": hit, "int": hit}), dict(typePair=hit, exitPair=hit),
                dict(command="x", path="a", accepted=hit, bsonTypes={"int": hit, "bool": miss}),
                dict(command="x", path="b", accepted=miss, typePair=miss)]
        counts, missing = view.boundaries(rows)
        self.assertEqual(counts, {"ordinary": 1, "exit": 1, "service": 1, "multiple": 1, "overlap": 1})
        self.assertEqual(missing, [("x.a", True), ("x.b", False)])
