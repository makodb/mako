"""One offline gate, fresh MongoDB workers and independent verdicts."""

from contextlib import redirect_stdout
from io import StringIO
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import main
import run


def simulated(args, checked):
    with args.log.open("a") as f:
        print(os.getpid(), args.suite, checked[1], args.offline_checks["tests"], file=f)
    if args.suite == "settings":
        raise RuntimeError("broken invocation")
    return {"exchange": 3, "x509": 1, "reads": 0}[args.suite]


class MongoDBSuiteChecks(unittest.TestCase):
    def test_selection_is_unambiguous(self):
        parse = main.command_line().parse_args
        self.assertEqual(main.selections(parse(["run", "mongodb"])), ["all"])
        for target, extra in (("memory", []), ("durable", []), ("mongodb", ["--case", "x509_named"]),
                              ("mongodb", ["--suite", "x509"])):
            args = parse(["run", target, "--also-suite", "x509", *extra])
            with self.assertRaises(ValueError):
                main.selections(args)

    def test_verdicts_complete_in_order_and_harness_failures_interrupt(self):
        groups = ((["exchange", "x509", "reads"], 1), (["reads", "exchange"], 3),
                  (["reads", "settings", "x509"], None))
        for names, status in groups:
            argv = ["run", "mongodb", "--suite", names[0], "--offline"]
            for name in names[1:]:
                argv.extend(("--also-suite", name))
            args = main.command_line().parse_args(argv)
            with (tempfile.TemporaryDirectory() as root, redirect_stdout(StringIO()),
                  patch.object(run, "evaluate", simulated), patch.object(main, "command_line") as parser,
                  patch.object(main, "check", return_value={"tests": 17}) as check,
                  patch.object(main.contract, "harness_id", return_value="checked"),
                  patch.object(main.contract, "contract_id", return_value="frozen")):
                args.log = Path(root) / "order"
                parser.return_value.parse_args.return_value = args
                if status:
                    with self.assertRaises(SystemExit) as stopped:
                        main.main()
                    self.assertEqual(stopped.exception.code, status)
                else:
                    with self.assertRaisesRegex(RuntimeError, "broken invocation"):
                        main.main()
                check.assert_called_once_with(args.check_jobs)
                rows = [line.split() for line in args.log.read_text().splitlines()]
                expected = names if status else names[:2]
                self.assertEqual([row[1:] for row in rows], [[k, "checked", "17"] for k in expected])
                self.assertEqual(len({os.getpid(), *(int(row[0]) for row in rows)}), 1 + len(expected))

    def test_changed_compilation_stops_before_selection(self):
        with (patch.object(run, "selected") as select, patch.object(run.contract, "contract_id", return_value="a"),
              patch.object(run.contract, "harness_id", return_value="b")):
            for stale in (("a", "different"), ("different", "b")):
                with self.assertRaisesRegex(RuntimeError, "between MongoDB suites"):
                    run.evaluate(None, stale)
                select.assert_not_called()
