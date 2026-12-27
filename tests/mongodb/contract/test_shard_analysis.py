from dataclasses import replace
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import contract
from mongo80 import shard_analysis as analysis
from mongo80.terms import FrequentValues, Step, Violation, check
import shell_client


class ShardAnalysis(unittest.TestCase):
    def test_full_population_metrics(self):
        rows = analysis.population()
        self.assertEqual(len(rows), 55)
        expected = analysis.metrics(rows, "code")
        values = [{"value": {"code": k}, "frequency": 10 - k} for k in reversed(range(5))]
        got = {"isUnique": False, "numDistinctValues": 10, "numDocsTotal": 55,
               "numDocsSampled": 55, "monotonicity": {"type": "unknown"},
               "mostCommonValues": values, "avgDocSizeBytes": 31}
        check(expected, got, {})
        for key, bad in (("numDocsSampled", 54), ("numDocsTotal", 56), ("isUnique", True),
                         ("numDistinctValues", 55), ("monotonicity", {"type": "unstable"}),
                         ("numOrphanDocs", 1), ("avgDocSizeBytes", 0), ("avgDocSizeBytes", 31.7)):
            with self.subTest(key=key), self.assertRaises(Violation):
                check(expected, {**got, key: bad}, {})

    def test_cutoff_ties_and_input_order(self):
        top = FrequentValues("k", {1: 3, 2: 2, 3: 2, 4: 1}, 2)
        first, second, third, last = [{"value": {"k": k}, "frequency": n} for k, n in top.counts.items()]
        check(top, [first, second], {})
        check(top, [third, first], {})
        for wrong in ([first], [first, last], [first, first], [second, third], [first, None],
                      [first, {**second, "frequency": 1}], [first, {**second, "value": {"k": True}}],
                      [first, {**second, "value": {"k": 2, "extra": 1}}]):
            with self.subTest(wrong=wrong), self.assertRaises(Violation):
                check(top, wrong, {})

    def test_collection_method_requires_known_history(self):
        plans = list(analysis.histories())
        self.assertEqual(contract.compile_plans("shard-analysis"), plans)
        for plan in plans:
            self.assertEqual([s.command for s in plan.steps],
                             ["insert", "createIndexes", "analyzeShardKey", "find"])
            step = plan.steps[2]
            self.assertIs(type(step), analysis.Analyze)
            self.assertEqual(step.expect.fields["success"],
                             plan.name in ("analyze_unique", "analyze_repeated", "analyze_few"))
            if plan.name in ("analyze_missing", "analyze_sparse", "analyze_partial"):
                self.assertEqual(step.rules, ("analysis.index",))
            raw = Step(step.rules, step.request, step.expect)
            for steps in (plan.steps[:-1], (*plan.steps[:2], raw, plan.steps[3])):
                with self.assertRaisesRegex(ValueError, "invalid collection method"):
                    contract.validate([replace(plan, steps=steps)], contract.rulebook())

    @patch("shell_client.subprocess.run")
    def test_direct_invocation_never_interprets_user_source(self, runner):
        step = next(analysis.histories()).steps[2]
        observation = {"success": False, "serverError": 9}
        runner.return_value = subprocess.CompletedProcess([], 0, "info\n" + shell_client.MARKER +
                                                          json.dumps(observation) + "\n", "")
        actual = shell_client.invoke("shell", 30001, step)
        check(step.expect, actual, {})
        self.assertEqual(actual, observation)
        argv = runner.call_args.args[0]
        self.assertEqual(argv, ["shell", "--nodb", "--norc", "--quiet", "--eval", shell_client.PROGRAM])
        env = runner.call_args.kwargs["env"]
        self.assertEqual(json.loads(env["MAKO_SHELL_CALL"]), {**step.request, "port": 30001})
        self.assertFalse(Path(env["HOME"]).exists())
        self.assertIn("127.0.0.1", shell_client.PROGRAM)
        self.assertIn("disableTelemetry()", shell_client.PROGRAM)
        invalid = replace(step, request={**step.request, "database": "unknown"})
        with self.assertRaises(ValueError):
            shell_client.invoke("shell", 30001, invalid)
        self.assertEqual(runner.call_count, 1)

    @patch("shell_client.subprocess.run")
    def test_crash_timeout_and_bad_framing_cannot_count_as_rejection(self, runner):
        step = next(analysis.histories()).steps[2]
        valid = shell_client.MARKER + '{"success":false,"serverError":9}\n'
        for code, stdout in ((1, valid), (0, valid + valid), (0, ""), (0, shell_client.MARKER + "2"),
                             (0, "failed")):
            runner.return_value = subprocess.CompletedProcess([], code, stdout, "")
            with self.assertRaises(ValueError):
                shell_client.invoke("shell", 30001, step)
        runner.side_effect = subprocess.TimeoutExpired("shell", 45)
        with self.assertRaisesRegex(ValueError, "timed out"):
            shell_client.invoke("shell", 30001, step)
