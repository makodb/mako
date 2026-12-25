from dataclasses import replace
import unittest

from mongo80 import api_stable_exchange as m
from mongo80.terms import Violation, check
import run
import sources
import stable_fields


class StableExchange(unittest.TestCase):
    def test_internal_and_external_acceptance_are_separate(self):
        rows = sources.rows("declarations")
        fields, _ = stable_fields.inventory(rows)
        selected = {i for i, f in enumerate(fields)
                    if f["command"] == "aggregate" and f["path"].split(".")[0] == "exchange"}
        self.assertEqual(len(selected), 8)
        for driver in (False, True):
            programs = {h.name: ("all", h) for h in m.histories(driver=driver)}
            sites = stable_fields.collect(programs, rows, set())["sites"]
            covered = {i for s in sites for i in s["fields"]} & selected
            self.assertEqual(covered, set() if driver else selected)

    def test_alternate_is_bounded_to_the_internal_trial(self):
        h = m.producer(True)
        trial, control = h.steps[2:]
        self.assertEqual({**control.request, "apiVersion": "1", "apiStrict": True}, trial.request)
        self.assertEqual(trial.expect, control.expect)
        self.assertIsNone(control.review)
        self.assertEqual(trial.review.rule, m.EXCLUDED)
        failure = {"ok": 0., "errmsg": "excluded", "code": 323}
        check(trial.review.expect, failure, {})
        with self.assertRaises(Violation):
            check(trial.review.expect, {**failure, "cursors": []}, {})
        with self.assertRaises(Violation):
            check(trial.expect, failure, {})
        self.assertTrue(run.independent_tail(h, 3))
        self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 3))

    def test_range_request_retains_all_arguments_and_drops_only_exchange(self):
        for extended in (False, True):
            internal = m.producer(extended).steps[2]
            for driver in (False, True):
                plan = m.external_range(extended, driver=driver)
                trial, control, final = plan.steps[-3:]
                self.assertIsNone(stable_fields.admitted(trial))
                self.assertIsNotNone(stable_fields.admitted(control))
                if driver:
                    body = trial.expect.fields["events"][0]["command"].fields
                    ordinary = control.expect.fields["events"][0]["command"].fields
                else:
                    body = {k: v for k, v in trial.request.items() if k != "$db"}
                    ordinary = {k: v for k, v in control.request.items() if k != "$db"}
                self.assertEqual(body, {k: v for k, v in internal.request.items() if k != "$db"})
                self.assertEqual(ordinary, {k: v for k, v in body.items() if k != "exchange"})
                self.assertEqual(final.command, "find")
                self.assertTrue(run.independent_tail(plan, len(plan.steps) - 2))

    def test_precedence_is_stricter_than_the_release_assertion(self):
        for factory in (m.external, m.external_range):
            for flag in (False, True):
                step = factory(flag, driver=False).steps[1]
                call = factory(flag, driver=True).steps[2]
                for case, rule in ((step, m.FIRST), (call, m.CLIENT_FIRST)):
                    self.assertEqual(case.review.rule, rule)
                    comparison = case.review.expect
                    if case is call:
                        self.assertEqual(comparison.fields["error"].fields["code"], 2)
                        comparison = comparison.fields["reply"]
                    check(comparison, {"ok": 0., "code": 2, "errmsg": "bad"}, {})
                    with self.assertRaises(Violation):
                        check(comparison, {"ok": 0., "code": 323, "errmsg": "strict"}, {})

    def test_driver_requires_a_single_published_error_code(self):
        for concern in (False, True):
            h = m.external(concern, driver=True)
            trial, control = h.steps[2:4]
            cmd = dict(trial.request["command"])
            del cmd["exchange"]
            self.assertEqual(cmd, control.request["command"])
            fields = trial.expect.fields
            for code in (2, 323):
                env = {}
                check(fields["reply"], {"ok": 0., "errmsg": "test", "code": code}, env)
                check(fields["error"], {"domain": "server", "message": "test", "code": code}, env)
                with self.assertRaises(Violation):
                    check(fields["error"], {"domain": "server", "message": "test", "code": 325 - code}, env)
            with self.assertRaises(Violation):
                check(fields["reply"], {"ok": 0., "errmsg": "test", "code": 14}, {})
