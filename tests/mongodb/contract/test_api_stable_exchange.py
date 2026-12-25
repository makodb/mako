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
