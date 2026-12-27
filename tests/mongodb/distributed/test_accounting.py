"""Synthetic runner output tests. These never connect to any database."""

from copy import deepcopy
import unittest

import run_upstream  # Sets up the contract imports used by upstream_driver.
import upstream_driver


class Accounting(unittest.TestCase):
    def setUp(self):
        self.name = "/crud/unified/example"
        self.cases = [{"description": "write", "operations": [{"name": "insertOne"}]}]
        self.report = {"framework": {"skipLiveTests": False}, "options": {"fork": False},
                       "results": [{"test_file": self.name, "status": "pass"}]}
        self.log = 'running test: write\nDEBUG: mongoc: running operation: {"name":"insertOne"}\n'

    def test_requires_exact_file_live_execution_and_each_operation(self):
        def check(log, report):
            return upstream_driver.check_results(self.name, self.cases, report, log)

        self.assertEqual(check(self.log, self.report)["passed"][0]["operations"], 1)
        for log in ("", "running test: write\n", self.log * 2, self.log.replace("insertOne", "deleteOne"),
                    self.log.replace("write", "other"), self.log + "SKIPPING test 'write'"):
            with self.assertRaises(ValueError):
                check(log, self.report)
        for field, key, changed in [("framework", "skipLiveTests", True), ("options", "fork", True),
                                    ("results", "status", "skip"), ("results", "test_file", "/different")]:
            report = deepcopy(self.report)
            row = report[field][0] if field == "results" else report[field]
            row[key] = changed
            with self.assertRaises(ValueError):
                check(self.log, report)

    def test_filtered_repetition_must_run_exactly_the_selected_case(self):
        self.cases.append({"description": "second", "operations": [{"name": "find"}]})
        log = self.log + "running test: second\nSKIPPING test 'second'. Reason: 'skipped by MONGOC_JSON_SUBTEST'\n"
        result = upstream_driver.check_results(self.name, self.cases, self.report, log, only=0)
        self.assertEqual([item["index"] for item in result["passed"]], [0])
        with self.assertRaises(ValueError):
            upstream_driver.check_results(self.name, self.cases, self.report, log)
        with self.assertRaises(ValueError):
            upstream_driver.check_results(self.name, self.cases, self.report, log, only=1)

    def test_selection_includes_recovery_cases(self):
        suites = upstream_driver.selection()
        self.assertIn(run_upstream.TRANSACTIONS, suites)
        self.assertIn(run_upstream.RETRY, suites)


if __name__ == "__main__":
    unittest.main()
