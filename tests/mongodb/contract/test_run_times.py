from datetime import datetime, timezone
import json
from pathlib import Path
import tempfile
import unittest

import run_times as timings


def iso(second):
    return datetime.fromtimestamp(second, timezone.utc).isoformat()


def run_at(second, length=5, **fields):
    return {"target": "mongodb", "suite": "all", "timeUTC": iso(second), "wholeSuite": True,
            "secondsIncludingStartup": length, "specSHA256": "a", "harnessSHA256": "b", **fields}


def summary(*rows, start=0, end=100):
    return timings.summarize([timings.metadata(r) for r in rows], start, end)


class TimingTests(unittest.TestCase):
    def test_overlap_and_partial_runs_at_both_edges(self):
        out = summary(run_at(10, 30), run_at(25, 30, wholeSuite=False), run_at(33, 40, suite="short"),
                      run_at(47, 30, target="driver-model"), start=20, end=60)
        self.assertEqual(out["broadSelections"], 1)
        self.assertEqual(out["medianBroadSeconds"], 30)
        self.assertEqual(out["reports"], {"mongodb": 3, "driver-model": 1})
        self.assertEqual(out["phases"]["mongoAll"]["additionalSeconds"], 20)
        self.assertEqual(out["phases"]["mongoOther"], {"seconds": 35, "additionalSeconds": 20})
        self.assertEqual(out["phases"]["privateDriver"], {"seconds": 13, "additionalSeconds": 0})
        self.assertEqual(out["coveredSeconds"], 40)
        self.assertEqual(out["unaccountedSeconds"], 0)

    def test_two_new_batches_same_duration_and_one_shared_check(self):
        first = {"preparationSeconds": 2, "seconds": 3, "preparationUTC": iso(0), "checksUTC": iso(2)}
        next_check = dict(first, preparationUTC=iso(30), checksUTC=iso(32))
        rows = [run_at(6, offlineChecks=first, selectionUTC=iso(5), liveUTC=iso(8)),
                run_at(15, offlineChecks=first, selectionUTC=iso(14), liveUTC=iso(17), suite="other"),
                run_at(37, offlineChecks=next_check, selectionUTC=iso(35), liveUTC=iso(40))]
        result = summary(*reversed(rows))
        self.assertEqual(result["estimatedReports"], 0)
        phases = result["phases"]
        self.assertEqual(phases["compilation"]["additionalSeconds"], 4)
        self.assertEqual(phases["offlineTests"]["additionalSeconds"], 6)
        self.assertEqual(phases["selectionAndAdapters"]["additionalSeconds"], 11)
        self.assertEqual(result["coveredSeconds"], 36)
        self.assertEqual(sum(x["additionalSeconds"] for x in phases.values()), result["coveredSeconds"])

    def test_older_batches_deduplicate_before_window_clipping(self):
        check = {"preparationSeconds": 5, "seconds": 10}
        history = {"k" + str(i): "digest" for i in range(1001)}
        first = run_at(20, offlineChecks=check, historySHA256=history)
        del first["wholeSuite"]
        other = run_at(50, offlineChecks=check, wholeSuite=False)
        self.assertEqual(summary(other, first)["coveredSeconds"], 25)
        window = summary(other, first, start=26)
        self.assertEqual(window["coveredSeconds"], 5)
        self.assertEqual(window["estimatedReports"], 1)
        self.assertEqual(window["broadSelections"], 0)

    def test_c_preparation_is_shared(self):
        for common in ({}, {"sharedPreparationUTC": iso(5)}):
            cases = [run_at(i, 15, target="driver-model", sharedPreparationSeconds=10, **common)
                     for i in (15, 20, 25)]
            self.assertEqual(summary(*cases)["coveredSeconds"], 25)
            self.assertEqual(summary(*cases, start=21)["coveredSeconds"], 9)

    def test_unsupported_time_or_duration(self):
        with self.assertRaises(ValueError):
            timings.timestamp("2026-12-22")
        with self.assertRaises(ValueError):
            summary(start=100)
        for seconds in (False, -1, float("inf"), float("nan")):
            with self.assertRaises(ValueError):
                summary(run_at(0, seconds))
        with self.assertRaises(ValueError):
            summary(run_at(0, 1, sharedPreparationSeconds=4))
        with self.assertRaises(ValueError):
            summary(run_at(5, liveUTC=iso(4)))

    def test_report_privacy_and_incomplete_files(self):
        with tempfile.TemporaryDirectory() as path:
            reports = Path(path) / "mongodb"
            reports.mkdir()
            (reports / "partial.json").write_text("{")
            (reports / "complete.json").write_text(json.dumps(run_at(18, payload="not published")))
            result = timings.report(Path(path), iso(0), iso(30))
            self.assertEqual(result["unreadableReports"], 1)
            self.assertNotIn("not published", str(result))
            self.assertEqual(result["coveredSeconds"], 5)
            self.assertEqual(timings.report(Path(path), iso(0), iso(30), iso(32))["reports"], {})
