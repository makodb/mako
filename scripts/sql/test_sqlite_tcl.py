"""The Tcl runner must reject false passes and preserve partial results."""

from pathlib import Path
import tempfile
import unittest

from run_sqlite_tcl import MODES, compare, read_events


def sample():
    return {mode: dict(status="finished", returncode=0, omitted=[],
                       cases=[["a", "pass"], ["b", "pass"], ["a", "pass"]])
            for mode in MODES}


class TclRunnerTests(unittest.TestCase):
    def test_complete(self):
        self.assertEqual(compare(sample()), ({"matched": 3}, True))

    def test_duplicate_names_missing_and_unfinished(self):
        runs = sample()
        runs["model"]["cases"] = [["a", "pass"], ["a", "unfinished"]]
        self.assertEqual(compare(runs), ({"matched": 1, "not_completed": 2}, False))

    def test_reference_and_control_gaps(self):
        runs = sample()
        runs["original"]["cases"][0][1] = "fail"
        runs["control"]["cases"][1][1] = "fail"
        runs["model"]["cases"][2][1] = "fail"
        self.assertEqual(compare(runs), ({"reference_failure": 1, "control_gap": 1,
                                          "model_failure": 1}, False))

    def test_non_green_files(self):
        for key, value in [("status", "timeout"), ("status", "incomplete"),
                           ("status", "unsupported"), ("returncode", -6),
                           ("omitted", ["x"])]:
            with self.subTest(key=key, value=value):
                runs = sample()
                runs["model"][key] = value
                self.assertFalse(compare(runs)[1])
        runs = sample()
        runs["model"]["cases"].append(["extra", "pass"])
        self.assertFalse(compare(runs)[1])
        runs = sample()
        for run in runs.values():
            run["cases"].clear()
        self.assertFalse(compare(runs)[1])

    def test_event_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "events.tsv"
            path.write_text("begin\t61\npass\t61\nbegin\t62\n")
            self.assertEqual(read_events(path), ([["a", "pass"], ["b", "unfinished"]], [], None))
            path.write_text("begin\t61\npass\t62\n")
            with self.assertRaises(ValueError):
                read_events(path)


if __name__ == "__main__":
    unittest.main()
