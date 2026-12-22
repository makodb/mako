from contextlib import redirect_stderr
from io import StringIO
import unittest
from unittest.mock import patch

import offline_checks as checks


class OfflineTests(unittest.TestCase):
    def test_reconcile_by_index_and_discovered_count(self):
        first, second = (0, 2, True, ""), (1, 1, True, "")
        checks.reconcile([2, 1], [second, first])
        for bad in ([first, first], [first], [first, second, second],
                    [first, (1, 0, True, "")], [second, (2, 2, True, "")]):
            with self.assertRaises(ValueError):
                checks.reconcile([2, 1], bad)

    def test_worker_reports_failure_and_preserves_diagnostics(self):
        def reject():
            self.fail("example rejected")
        module = unittest.TestSuite([unittest.FunctionTestCase(reject)])
        with patch.object(checks, "_MODULES", ()):
            checks.initialize((module,))
            result = checks.execute(0)
        self.assertEqual(result[:3], (0, 1, False))
        errors = StringIO()
        with redirect_stderr(errors), self.assertRaises(SystemExit) as error:
            checks.reconcile([1], [result])
        self.assertEqual(error.exception.code, 1)
        self.assertIn("example rejected", errors.getvalue())

    def test_serial_and_parallel_have_the_same_coverage(self):
        for jobs in (1, 2):
            groups = unittest.TestSuite(unittest.TestSuite(
                unittest.FunctionTestCase(lambda: None) for _ in range(n)) for n in (1, 2, 3))
            with redirect_stderr(StringIO()):
                result = checks.evaluate(groups, jobs)
            self.assertEqual((result["workers"], result["tests"], result["modules"]), (jobs, 6, 3))

    def test_no_empty_or_invalid_execution(self):
        with self.assertRaisesRegex(ValueError, "no offline tests"):
            checks.evaluate(unittest.TestSuite())
        for jobs in (True, 0, -1, 9):
            with self.assertRaisesRegex(ValueError, "jobs"):
                checks.evaluate(unittest.TestSuite(), jobs)
