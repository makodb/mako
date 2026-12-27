"""Recheck each saved MongoDB report in the untouched parent process."""

from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import main
import reference_report
import run


def child(args, checked, *, return_path):
    if not return_path:
        raise ValueError("worker must return the report location")
    path = args.directory / (args.suite + ".json")
    path.write_text(json.dumps({"pid": os.getpid(), "suite": args.suite}))
    return {"reads": 0, "exchange": 3, "x509": 1}[args.suite], path


class ReportReplay(unittest.TestCase):
    def test_complete_mongodb_only(self):
        parse = main.command_line().parse_args
        for args in (["memory"], ["durable"], ["mongodb", "--case", "one"]):
            with self.assertRaisesRegex(ValueError, "complete MongoDB suites"):
                main.selections(parse(["run", *args, "--audit-report"]))

    def test_fresh_child_then_parent_audit(self):
        for names in (["reads"], ["exchange", "x509", "reads"]):
            argv = ["run", "mongodb", "--suite", names[0], "--offline", "--audit-report"]
            for name in names[1:]:
                argv.extend(("--also-suite", name))
            args = main.command_line().parse_args(argv)
            seen = []

            def consume(path, name, checked, offline, hashes, code):
                data = json.loads(path.read_text())
                self.assertNotEqual(data["pid"], os.getpid())
                self.assertEqual((data["suite"], checked, offline, hashes),
                                 (name, ("frozen", "runner"), {"tests": 4}, {"verified": "inputs"}))
                seen.append((name, code))
                return "passed" if not code else "failed" if code == 1 else "public-difference"

            with (tempfile.TemporaryDirectory() as tmp, redirect_stdout(StringIO()),
                  patch.object(main, "command_line") as parser,
                  patch.object(main.contract, "contract_id", return_value="frozen"),
                  patch.object(main.contract, "harness_id", return_value="runner"),
                  patch.object(main, "check", return_value={"tests": 4}) as check,
                  patch.object(main.contract_export, "models", return_value=("all",)),
                  patch.object(main.contract_export, "verify", return_value={"verified": "inputs"}) as verify,
                  patch.object(run, "evaluate", child), patch.object(reference_report, "replay", consume)):
                args.directory = Path(tmp)
                parser.return_value.parse_args.return_value = args
                if len(names) > 1:
                    with self.assertRaises(SystemExit) as exit_code:
                        main.main()
                    self.assertEqual(exit_code.exception.code, 1)
                else:
                    main.main()
                check.assert_called_once_with(args.check_jobs)
                verify.assert_called_once_with(("all",), complete=True)
                self.assertEqual(seen, [(n, {"exchange": 3, "x509": 1, "reads": 0}[n]) for n in names])

    def test_report_binding_and_exit_code(self):
        checks = {"tests": 17, "checksUTC": "now"}
        report = {"specSHA256": "contract", "harnessSHA256": "runner", "offlineChecks": checks,
                  "wholeSuite": True}
        identities = ("contract", "runner")
        with (tempfile.TemporaryDirectory() as root,
              patch.object(main.contract, "contract_id", return_value="contract"),
              patch.object(main.contract, "harness_id", return_value="runner"),
              patch.object(main.contract, "rulebook", return_value={}),
              patch.object(run, "selected", return_value=["plan"]),
              patch.object(reference_report, "audit_one") as audit):
            path = Path(root) / "test.json"

            def replay(code=0):
                return reference_report.replay(path, "reads", identities, checks, {}, code)

            path.write_text('{"key":1,"key":2}')
            with self.assertRaisesRegex(ValueError, "duplicate"):
                replay()
            for changed in ({"wholeSuite": False}, {"specSHA256": "bad"}, {"harnessSHA256": "bad"},
                            {"offlineChecks": {"tests": 17, "checksUTC": "earlier"}}):
                path.write_text(json.dumps({**report, **changed}))
                with self.assertRaises(ValueError):
                    replay()
            audit.assert_not_called()
            path.write_text(json.dumps(report))
            for verdict, code in (("passed", 0), ("source-review", 3), ("public-difference", 3), ("failed", 1)):
                audit.return_value = {"verdict": verdict}
                self.assertEqual(replay(code), verdict)
                audit.assert_called_with(("mongodb", "reads"), ["plan"], report, {}, {})
                with self.assertRaisesRegex(ValueError, "exit code"):
                    replay(0 if code else 1)
            audit.return_value = {"verdict": "passed"}
            with patch.object(main.contract, "harness_id", side_effect=["runner", "changed"]):
                with self.assertRaisesRegex(ValueError, "after replay"):
                    replay()
