from contextlib import redirect_stderr
import gc
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import contract
import contract_export
import main
import offline_checks as checks
from mongo80.terms import Bind, Contains, IfPresent, Kind, Long, OneOf, Ref


class OfflineTests(unittest.TestCase):
    def test_planned_coverage_is_one_per_run_and_each_view_owns_its_data(self):
        doc = {"fields": {"find": {"release": {"inputs": [1]}}}}
        with patch.object(checks, "_COVERAGE", None), patch.object(contract, "coverage", return_value=doc) as build:
            with self.assertRaisesRegex(RuntimeError, "failed assertion"):
                with checks.shared_coverage():
                    whole = checks.planned()
                    whole["fields"].clear()
                    checks.planned("fields", "find", "release", "inputs").append(2)
                    self.assertEqual(checks.planned("fields", "find", "release"), {"inputs": [1]})
                    with self.assertRaisesRegex(RuntimeError, "already active"):
                        with checks.shared_coverage():
                            self.fail()
                    raise RuntimeError("failed assertion")
            build.assert_called_once_with(details=True)
            self.assertIsNone(checks._COVERAGE)
            with checks.shared_coverage():
                self.assertEqual(checks.planned(), doc)
            self.assertEqual(build.call_count, 2)

    def test_standalone_projection_preserves_the_command_interface(self):
        item = {"release": {"inputs": [1]}, "optionEvidence": {"other": True}}
        with patch.object(checks, "_COVERAGE", None), patch.object(contract, "coverage",
                                                                 return_value={"count": item}) as build:
            self.assertEqual(checks.planned("fields", "count"), {"release": {"inputs": [1]}})
            build.assert_called_once_with(command="count")
            self.assertIn("optionEvidence", item)

    def test_module_selection_is_exact_and_cannot_filter_deployments(self):
        names = ["test_router_options", "test_cursor_outage"]
        parser = main.command_line()
        args = parser.parse_args(["check", "--module", names[0], "--module", names[1]])
        with (redirect_stderr(StringIO()), patch.object(checks, "evaluate") as evaluate,
              patch.object(contract, "compile_plans", side_effect=AssertionError("unexpected full compilation"))):
            main.check_modules(args.module, args.check_jobs)
            evaluate.assert_called_once()
            tests, jobs = evaluate.call_args.args
            self.assertEqual(jobs, checks.DEFAULT_JOBS)
            self.assertEqual(len(list(tests)), 2)
            for group, name in zip(tests, names, strict=True):
                self.assertEqual(group.countTestCases(),
                                 unittest.defaultTestLoader.loadTestsFromName(name).countTestCases())
            for action in (["run", "memory"], ["run", "durable"], ["run", "mongodb"], ["commit-boundaries"]):
                with self.assertRaises(SystemExit):
                    parser.parse_args([*action, "--module", names[0]])
            for bad in ([], [names[0]] * 2, ["test_*"], ["../test_router_options"], ["driver"], ["test_missing"]):
                with self.assertRaises(ValueError):
                    main.check_modules(bad, 1)
            evaluate.assert_called_once()

    def test_compiler_restores_cycle_collection_even_for_a_failed_nested_export(self):
        initial = gc.isenabled()
        try:
            for enabled in (True, False):
                (gc.enable if enabled else gc.disable)()
                with self.assertRaisesRegex(ValueError, "empty history selection"):
                    with contract.defer_cycle_scans():
                        self.assertFalse(gc.isenabled())
                        contract_export.hashes([])
                self.assertEqual(gc.isenabled(), enabled)
        finally:
            (gc.enable if initial else gc.disable)()

    def test_literal_siblings_cannot_hide_a_symbolic_term(self):
        ref = Ref("id")
        bind = Bind("id", Kind.LIVE_CURSOR)
        data = [None, 1, False, Long(2), 0.5, b"id", "ok", Kind.STRING]
        nested = Contains({"list": [*data, {"value": (ref, bind)}]})
        self.assertEqual(list(contract.handles(nested)), [ref, bind])
        with self.assertRaisesRegex(ValueError, "optional terms"):
            list(contract.handles(IfPresent(nested)))
        with self.assertRaisesRegex(ValueError, "same handle contract"):
            list(contract.handles(OneOf((nested, Contains({"list": data})))))

    def test_offline_source_scan_still_checks_nested_syntax(self):
        with TemporaryDirectory() as root, patch.object(contract.sources, "SPEC", Path(root)):
            folder = Path(root) / "mongo80"
            folder.mkdir()
            path = folder / "plan.py"
            path.write_text("from . import model\nfrom datetime import datetime, timezone\nimport math\n")
            contract.isolated()
            for expr, reason in (("from os import getenv", "dependency"), ("import socket", "dependency"),
                                 ("from datetime import datetime", "dependency"),
                                 ("return open('file')", "external input"), ("return date.today()", "clock")):
                path.write_text(f"def plan():\n    {expr}\n")
                with self.assertRaisesRegex(ValueError, reason):
                    contract.isolated()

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
            with redirect_stderr(StringIO()), patch.object(checks.gc, "freeze", wraps=gc.freeze) as freeze:
                result = checks.evaluate(groups, jobs)
            self.assertEqual((result["workers"], result["tests"], result["modules"]), (jobs, 6, 3))
            freeze.assert_not_called()  # The parent never freezes its own objects.

    def test_no_empty_or_invalid_execution(self):
        with self.assertRaisesRegex(ValueError, "no offline tests"):
            checks.evaluate(unittest.TestSuite())
        for jobs in (True, 0, -1, 9):
            with self.assertRaisesRegex(ValueError, "jobs"):
                checks.evaluate(unittest.TestSuite(), jobs)
