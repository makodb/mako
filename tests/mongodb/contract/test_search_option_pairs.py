"""Search validation and forwarding require independent observations."""

from collections import defaultdict
from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import ledger
import option_evidence
import option_report
import search_target
from mongo80 import search_option_pairs as cases, stable_client
from mongo80.terms import Binary, Violation, check


class SearchOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))
        _, manual = ledger.options(cls.raw)
        cls.manual = {k: manual[k] for k in cases.SCOPE}

    def test_separate_local_and_conditional_contrasts(self):
        sites = defaultdict(list)
        remote = next(s for s in self.raw[0].steps if cases.FORWARDED in s.rules)
        for plan in self.raw:
            for i, step in enumerate(plan.steps, 1):
                sites[step.command].append((step, {"suite": "all", "profile": plan.profile,
                                                   "history": plan.name, "step": i, "verified": step is not remote}))
        evidence = option_evidence.collect(self.manual, sites)
        counts = evidence["totals"]
        self.assertEqual(counts["typePair"], {"planned": 9, "passed": 9})
        self.assertEqual(counts["paired"], counts["typePair"])
        self.assertEqual(counts["forwardedPair"], {"planned": 16, "passed": 15})
        self.assertEqual(counts["forwardedType"], counts["forwardedPair"])
        self.assertEqual(counts["accepted"], {"planned": 25, "passed": 25})
        for row in evidence["options"]:
            self.assertNotEqual("typePair" in row, "forwardedPair" in row)
        names = {p.name for p in self.raw}
        failed = [{"history": self.raw[0].name, "profile": self.raw[0].profile, "command": cases.CREATE,
                   "step": self.raw[0].steps.index(remote) + 1}]
        data = {"optionEvidence": evidence, "suites": ["all"],
                "paths": {"manualOptions": {"total": 25, "passedPositive": 25, "plannedPositive": 25}}}
        fields = {(r["command"], r["path"]): {"type": r["type"], "cells": r["cells"]}
                  for r in evidence["options"]}
        result = option_report.reconcile(data, fields, names, failed)
        text = option_report.markdown({**result, "revision": "abc", "manual": "test/", "auditSHA256": "d"})
        self.assertIn("15 of", text)
        self.assertIn("Hosted validation remains untested", text)
        bad = deepcopy(data)
        bad["optionEvidence"]["totals"]["paired"]["planned"] += 16
        with self.assertRaisesRegex(ValueError, "role totals"):
            option_report.reconcile(bad, fields, names, failed)

    def test_exact_user_command_including_the_invalid_leaf(self):
        env = {"collection": Binary(bytes(range(16)), 4)}
        for plan, client in zip(self.raw, self.client, strict=True):
            for step, call in zip(plan.steps, client.steps, strict=True):
                self.assertEqual(bool(step.peer), bool(call.peer))
                if not step.invalid_type:
                    continue
                script = search_target.Script()
                remote = cases.FORWARDED in step.rules
                self.assertIs(bool(step.peer), remote)
                if not remote:
                    with self.assertRaisesRegex(Violation, "unexpected search request"):
                        with script.exchange(step, env):
                            script.respond({"manageSearchIndex": cases.service.COLL})
                    continue
                cmd = {k: v for k, v in step.request.items() if k != "$db"}
                request = {"manageSearchIndex": cases.service.COLL, "collectionUUID": env["collection"],
                           "userCommand": cmd, "$db": step.request["$db"]}
                with script.exchange(step, env):
                    self.assertEqual(script.respond(request), cases.PEER_ERROR)
                with self.assertRaises(Violation):
                    with script.exchange(step, env):
                        script.respond({**request, "userCommand": {}})
                with self.assertRaises(Violation):
                    check(step.expect, {**cases.PEER_ERROR, "code": 14}, {})

    def test_no_fabricated_local_rejection_or_peer_receipt(self):
        plan = self.raw[0]
        i = next(i for i, step in enumerate(plan.steps) if cases.FORWARDED in step.rules)
        altered = replace(plan, steps=(*plan.steps[:i], replace(plan.steps[i], peer=()), *plan.steps[i+1:]))
        with self.assertRaisesRegex(ValueError, "validation boundary"):
            option_evidence.planned(self.manual, [altered])
        with self.assertRaisesRegex(ValueError, "invalid search peer"):
            contract.validate([altered], {}, "wire")
        client = self.client[0]
        modified = replace(client, steps=(*client.steps[:i], replace(client.steps[i], peer=()), *client.steps[i+1:]))
        with self.assertRaisesRegex(ValueError, "registered search constraint"):
            driver.live_search_constraint(None, 20306, modified, {})
