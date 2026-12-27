"""Process lifetime, owned operations and index groups in option coverage."""

from collections import defaultdict
from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import declaration_coverage
import ledger
import option_evidence
import option_report
import run
from mongo80 import operation_option_pairs as cases, stable_client
from mongo80.terms import ProcessExit


class OperationOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        _, manual = ledger.options(cls.raw)
        cls.manual = {k: manual[k] for k in cases.SCOPE}

    def test_process_exits_are_not_command_successes(self):
        sites = defaultdict(list)
        for plan in self.raw:
            for i, step in enumerate(plan.steps, 1):
                sites[step.command].append((step, {"suite": "all", "profile": plan.profile,
                                                   "history": plan.name, "step": i, "verified": True}))
        evidence = option_evidence.collect(self.manual, sites)
        self.assertEqual({k: v["passed"] for k, v in evidence["totals"].items()},
                         {"accepted": 7, "typedOnError": 10, "invalidType": 7, "typePair": 5,
                          "valuePair": 2, "cleanExit": 3, "exitPair": 2, "paired": 5})
        fields = {(r["command"], r["path"]): {"type": r["type"], "cells": r["cells"]}
                  for r in evidence["options"]}
        data = {"optionEvidence": evidence, "suites": ["all"],
                "paths": {"manualOptions": {"total": 10, "passedPositive": 7, "plannedPositive": 7}}}
        names = {p.name for p in self.raw}
        result = option_report.reconcile(data, fields, names, [])
        text = option_report.markdown({**result, "revision": "abc", "manual": "test/", "auditSHA256": "d"})
        self.assertIn("Clean process exits", text)
        self.assertIn("1/1 clean exits and 1/1 type pairs", text)
        for row in evidence["options"]:
            self.assertEqual("cleanExit" in row, row["command"] == "shutdown")
            self.assertEqual("accepted" in row, row["command"] != "shutdown")
        bad = deepcopy(data)
        x = next(r for r in bad["optionEvidence"]["options"] if "exitPair" in r)
        x["exitPair"]["example"]["profile"] = "standalone"
        with self.assertRaisesRegex(ValueError, "private shutdown"):
            option_report.reconcile(bad, fields, names, [])
        steps = cases.shutdown().steps
        self.assertIs(type(steps[-1].expect), ProcessExit)
        self.assertEqual(steps[-1].expect.status, 0)
        self.assertEqual([s.command for s in steps[::2]], ["ping"] * 3)

    def test_other_error_cannot_replace_this_exit_pair(self):
        paths = cases.SCOPE["shutdown"]
        rows = [{"path": p, "status": "other", "outcomes": {"exit": 1, "error": 2}} for p in paths]
        checks = [(s, i) for i, s in enumerate(cases.shutdown().steps) if s.command == "shutdown"]
        declaration_coverage.dispositions("shutdown", rows, checks)
        self.assertEqual([row["example"] for row in rows], [5, 5])
        with self.assertRaisesRegex(ValueError, "missing exit"):
            declaration_coverage.dispositions("shutdown", rows, checks[:-1])
        with self.assertRaisesRegex(ValueError, "missing shutdown rejection for force"):
            declaration_coverage.dispositions("shutdown", rows, checks[1:])

    def test_workers_remain_held_until_the_control(self):
        plan = cases.cancel()
        worker = next(i for i, s in enumerate(plan.steps) if s.start_before)
        self.assertEqual(worker - plan.steps[worker].start_before, 2)
        bad, held, control = plan.steps[worker - 3:worker]
        self.assertEqual(bad.invalid_type, "op")
        self.assertEqual(held, cases.interrupt.snapshot(control.request["op"]))
        for plan in cases.builds():
            worker = next(i for i, s in enumerate(plan.steps) if s.start_before)
            self.assertEqual(worker - plan.steps[worker].start_before, 3)
            self.assertEqual(plan.steps[worker].command, "createIndexes")
            invalid = plan.steps[worker - 7:worker - 1:2]
            self.assertEqual([s.invalid_type for s in invalid], ["indexNames", "commitQuorum", None])
            good = plan.steps[worker - 1]
            self.assertEqual(invalid[-1].request["indexNames"], good.request["indexNames"][:1])
            for wait in plan.steps[worker - 6:worker - 1:2]:
                self.assertIn("quorum.unready", wait.rules)

    def test_only_original_owned_schedules(self):
        for plan in [cases.cancel(), cases.shutdown(), *cases.builds()]:
            steps = list(plan.steps)
            i = next(i for i, s in enumerate(steps) if s.invalid_type)
            step = steps[i]
            steps[i] = replace(step, request={**step.request, step.invalid_type: 11})
            with self.assertRaisesRegex(ValueError, "interruption|private shutdown|three-voter|private index build"):
                contract.validate([replace(plan, steps=tuple(steps))], {}, "wire")

    def test_ready_before_signalling_only_the_two_registered_voter_cases(self):
        from types import SimpleNamespace
        member = SimpleNamespace(profile="replica", port=27121)
        plans = [p for p in self.raw if p.profile == "replica"]
        plans.extend(stable_client.ordinary(cases.histories(driver=True)))
        with patch.object(run.wire, "connect") as opened, patch.object(run.wire, "exchange") as send:
            for p in plans:
                run.settle_stepdown(member, p)
                opened.assert_called_with(member.port)
                send.assert_called_with(opened.return_value.__enter__.return_value, 1,
                                        cases.replica.bootstrap().steps[1], {"member": "localhost:27121"})
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    run.settle_stepdown(member, replace(p, steps=p.steps[:-1]))
            run.settle_stepdown(member, cases.replica.bootstrap())
            self.assertEqual(send.call_count, 4)

    def test_stepdown_controls_use_both_transports(self):
        raw = [p for p in self.raw if p.profile == "replica"]
        client = list(stable_client.ordinary(cases.histories(driver=True)))
        self.assertEqual(len(raw), 2)
        for a, b in zip(raw, client, strict=True):
            for i, (s, call) in enumerate(zip(a.steps, b.steps, strict=True), 1):
                self.assertEqual(s.command, call.command)
                self.assertEqual(run.independent_tail(a, i), i in (2, 4, 5, 6))
                self.assertEqual(run.independent_tail(b, i), i in (2, 4, 5, 6))
                if i == 10:
                    self.assertEqual(s.request, {"replSetFreeze": 0, "$db": "admin"})
                    self.assertTrue(call.expect.fields["success"])
                if s.command == "replSetStepDown":
                    self.assertEqual(call.expect.fields["success"], i == 6)
                self.assertFalse(run.independent_tail(replace(a, steps=a.steps[:-1]), i))
