"""Synthetic Rust driver receipts, independent of Cargo and the deployment."""

from pathlib import Path
import unittest
from unittest.mock import Mock, patch

import run_upstream  # Sets up the contract imports.
import rust_runner as rust


class Receipts(unittest.TestCase):
    def setUp(self):
        self.path = Path("/sample/driver/../spec/crud/unified/file.json")
        self.cases = [{"index": i, "description": d, "operations": 1}
                      for i, d in enumerate(("find", "find: with limit", "insert"))]
        self.file = {"path": "crud/unified/file.json", "runner": "runner",
                     "cases": self.cases, "reason": None}
        self.identity = f'file ("{self.path}")'
        self.header = f"\n------------\nRunning tests from {self.identity}\n\n"
        self.log = self.header + "Executing find\nSkipping test case find: with limit: old server\nExecuting insert\n"
        self.stdout = "running 1 test\ntest runner ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;\n"

    def check(self, log, code=0, stdout=None, stderr=""):
        return rust._verdict(self.file, self.cases, self.path, "file", log, code,
                             self.stdout if stdout is None else stdout, stderr)

    def test_exact_order_and_skip_reason(self):
        passed, skipped, inserted = self.check(self.log)
        self.assertEqual([passed["status"], inserted["status"]], ["passed", "passed"])
        self.assertEqual((skipped["status"], skipped["reason"]), ("skipped", "old server"))

    def test_absent_file_missing_or_mismatched_receipts_are_errors(self):
        for log in ("", self.header, self.log.replace("file.json", "other.json"),
                    self.log.replace("Executing insert", ""), self.log + "Executing insert\n",
                    self.log.replace("Executing find", "Executing insert"),
                    self.log.replace("old server", ""), self.log.replace("find: with limit", "find")):
            with self.subTest(log=log), self.assertRaises(ValueError):
                self.check(log)

    def test_libtest_success_must_be_unambiguous(self):
        for output in ("running 0 tests", self.stdout * 2, self.stdout.replace("runner", "other"),
                       self.stdout.replace("1 passed", "0 passed")):
            with self.assertRaises(ValueError):
                self.check(self.log, stdout=output)
        for problem in ("worker panicked at abc", "failed disabling failpoint: failed"):
            with self.assertRaises(ValueError):
                self.check(self.log, stderr=problem)
        with self.assertRaises(ValueError):
            self.check(self.log, code=9)

    def test_file_skip_excludes_every_sibling_without_executing(self):
        log = f'Skipping deserializing "{self.path}"'
        self.assertEqual([r["status"] for r in self.check(log)], ["skipped"] * 3)
        log = (f"Skipping {self.identity}: client topology not compatible with test "
               "(required server parameters Document({}), actual Document({private}))")
        self.assertEqual(self.check(log)[0]["reason"], "(required server parameters Document({}))")
        with self.assertRaises(ValueError):
            self.check(log + "\nExecuting insert\n")

    def test_termination_cannot_credit_incomplete_case(self):
        log = self.header + "Executing find\nExecuting find: with limit\n"
        for rows in (self.check(log, code=None),
                     self.check(log, 101, "test runner ... FAILED\n", "panicked at assert")):
            self.assertEqual([r["status"] for r in rows], ["passed", "failed"])
        with self.assertRaises(ValueError):
            self.check(self.header, code=None)

    def test_resume_does_not_double_count_substring_matches(self):
        reset = Mock()
        first, second, last = (dict(case, status="passed") for case in self.cases)
        with patch.object(rust, "invoke", side_effect=[
            [dict(first, status="failed")], [second, last]
        ]) as invoke:
            rust._run_file(None, self.file, lambda: [], reset)
        reset.assert_called_once()
        self.assertEqual([c.args[-1] for c in invoke.call_args_list], [None, 1])
        counts = rust.summarize([self.file])["totals"]
        self.assertEqual((counts["failed"], counts["passed"], counts["operationsInPassedCases"]), (1, 2, 2))

    def test_malformed_output_blocks_remaining_cases(self):
        with patch.object(rust, "invoke", side_effect=ValueError("no file receipt")):
            rust._run_file(None, self.file, lambda: [], Mock())
        self.assertEqual(rust.summarize([self.file])["totals"]["blocked"], 3)

    def test_changed_skip_with_identical_totals_changes_digest(self):
        self.file["cases"] = self.check(self.log)
        before = rust.summarize([self.file])
        self.file["cases"][1]["reason"] = "new reason"
        after = rust.summarize([self.file])
        self.assertEqual(before["totals"], after["totals"])
        self.assertNotEqual(before["skipSHA256"], after["skipSHA256"])


if __name__ == "__main__":
    unittest.main()
