"""Type diversity across successful BSON comments and process exits."""

from collections import defaultdict
from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
import option_report
from mongo80 import bson_option_values as cases, stable_client
from mongo80.terms import Binary, same_pattern


class CommentValues(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        _, manual = ledger.options(cls.raw)
        cls.manual = {n: manual[n] for n in (*cases.VALUES, "setQuerySettings")}

    def test_all_additional_types_and_schedules(self):
        data = option_evidence.planned(self.manual, self.raw)
        types = {r["command"]: set(r["bsonTypes"]) for r in data["options"] if "bsonTypes" in r}
        self.assertEqual(set(types), set(self.manual))
        self.assertEqual(types["setQuerySettings"], {"object"})
        self.assertEqual(types["shutdown"], {"string"})
        self.assertEqual(types["usersInfo"], {"binData"})
        for plan in self.raw:
            for s in plan.steps:
                if "option.bson_comment" in s.rules:
                    self.assertTrue(same_pattern(s.request["comment"], cases.VALUES[s.command]))
        clients = list(stable_client.ordinary(cases.histories(driver=True)))
        self.assertEqual(len(clients), 8)
        for plan, client in zip(self.raw[:8], clients, strict=True):
            for s, call in zip(plan.steps, client.steps, strict=True):
                event, = call.expect.fields["events"]
                if "option.bson_comment" in s.rules:
                    self.assertTrue(same_pattern(event["command"].fields["comment"], s.request["comment"]))
                if s.command == "setQuerySettings":
                    self.assertEqual(event["command"].fields["settings"]["comment"], cases.SETTING)
                    self.assertEqual(call.expect.fields["reply"].fields["settings"]["comment"], cases.SETTING)

    def test_shape_requires_a_positive_observation_and_a_passing_receipt(self):
        plans = [cases.backup("first"), cases.cancel()]
        sites = defaultdict(list)
        failed = []
        for plan in plans:
            for i, s in enumerate(plan.steps, 1):
                if s.command != "fsync":
                    continue
                valid = plan is not plans[0]
                site = {"history": plan.name, "step": i, "profile": plan.profile}
                sites[s.command].append((s, {**site, "suite": "all", "verified": valid}))
                if not valid:
                    failed.append({**site, "command": s.command})
        evidence = option_evidence.collect({"fsync": self.manual["fsync"]}, sites)
        self.assertEqual(evidence["unrestricted"], {"paths": 1, "planned": 1, "passed": 0})
        manual = {(r["command"], r["path"]): {"type": r["type"], "cells": r["cells"]}
                  for r in evidence["options"]}
        totals = {status + "Positive": sum(len(r["cells"]) for r in evidence["options"]
                                            if r.get("accepted", {}).get(status)) for status in ("planned", "passed")}
        totals["total"] = evidence["cells"]
        data = {"optionEvidence": evidence, "suites": ["all"], "paths": {"manualOptions": totals}}
        names = {p.name for p in plans}
        result = option_report.reconcile(data, manual, names, failed)
        text = option_report.markdown({**result, "revision": "abc", "manual": "test/", "auditSHA256": "d"})
        self.assertIn("Unrestricted comment types", text)
        self.assertIn("object | string", text)
        for change, reason in (("missing", "BSON counts"), ("twice", "different BSON types"),
                               ("overstate", "unrestricted totals")):
            copy = deepcopy(data)
            current = copy["optionEvidence"]
            types = next(r["bsonTypes"] for r in current["options"] if "bsonTypes" in r)
            if change == "missing":
                del types["string"]
            elif change == "twice":
                types["array"] = types["object"]
            else:
                current["unrestricted"]["passed"] = 1
            with self.assertRaisesRegex(ValueError, reason):
                option_report.reconcile(copy, manual, names, failed)

    def test_mutations_fail_on_each_private_deployment(self):
        for plan in (cases.admin("bson_w"), cases.cancel(), cases.quorum(), cases.stop()):
            steps = list(plan.steps)
            i = next(i for i, step in enumerate(steps) if "option.bson_comment" in step.rules)
            steps[i] = replace(steps[i], request={**steps[i].request, "comment": Binary(b"other")})
            with self.assertRaisesRegex(ValueError, "administration|interruption|three-voter|private shutdown"):
                contract.validate([replace(plan, steps=tuple(steps))], {}, "wire")
