from dataclasses import replace
import unittest

import contract
from mongo80 import api_read_fields as m, api_strict_fields as api, stable
from mongo80.terms import Violation, check, same_pattern
import run
import sources
import strict_fields


class StrictReads(unittest.TestCase):
    def test_each_first_unstable_field_in_a_separate_request(self):
        fields = strict_fields.inventory(sources.rows("declarations"))
        self.assertEqual(len(fields), 141)
        self.assertEqual(len(strict_fields.roots(fields, {c for c, _ in fields})), 90)
        names = {"count", "find", "aggregate", "listCollections", "listIndexes"}
        expected = strict_fields.roots(fields, names)
        self.assertEqual(len(expected), 38)
        self.assertEqual({k for k in expected if fields[k]["ignored"]}, {("count", "fields")})
        for driver in (False, True):
            pairs = []
            for h in m.histories(driver=driver):
                seed, trial, control, read = h.steps[-4:]
                self.assertEqual((seed.command, read.command), ("insert", "find"))
                body, good = [s.request["command"] if driver else s.request for s in (trial, control)]
                key, = body.keys() - good.keys()
                self.assertEqual({k: v for k, v in body.items() if k != key}, good)
                pairs.append((trial.command, key))
                self.assertTrue(same_pattern(body[key], m.FIELDS[trial.command][key]))
                self.assertEqual(bool(getattr(trial, "review", None)), trial.command == "count")
                if driver:
                    self.assertEqual(h.steps[0].request["serverApi"], api.CONFIG)
                    for step in h.steps[1:]:
                        self.assertFalse(set(step.request["command"]) & set(stable.API_KEYS))
                        event, = step.expect.fields["events"]
                        started = event["command"]
                        self.assertIs(started.fields["apiStrict"], True)
                        self.assertEqual(started.fields["apiVersion"], "1")
                        self.assertIn("apiDeprecationErrors", started.absent)
            self.assertCountEqual(pairs, expected)

    def test_reject_code_name_and_independent_count(self):
        bad = {"ok": 0., "code": 323, "codeName": "APIStrictError", "errmsg": "unstable"}
        for driver in (False, True):
            trial = m.history("count", "fields", driver=driver).steps[-3]
            main, other = trial.expect, trial.review.expect
            if driver:
                self.assertTrue(same_pattern(main.fields["events"], other.fields["events"]))
                self.assertFalse(main.fields["success"])
                self.assertTrue(other.fields["success"])
                check(main.fields["error"], {"domain": "server", "code": 323, "message": "strict"}, {})
                main, other = main.fields["reply"], other.fields["reply"]
            check(main, bad, {})
            check(other, {"ok": 1., "n": 1}, {})
            for diff in ({"code": 322}, {"codeName": "APIVersionError"}, {"cursor": {}}):
                with self.assertRaises(Violation):
                    check(main, {**bad, **diff}, {})
            with self.assertRaises(Violation):
                check(other, {"ok": 1., "n": 0}, {})

    def test_only_exact_empty_source_list_and_independent_readback(self):
        rules = contract.rulebook()
        for driver in (False, True):
            h = m.empty_sources(driver=driver)
            self.assertEqual(h.name.removeprefix("driver-"), m.EMPTY_INPUT)
            self.assertTrue(run.independent_tail(h, len(h.steps) - 2))
            self.assertFalse(run.independent_tail(h, len(h.steps) - 3))
            trial = h.steps[-3]
            body = trial.request["command"] if driver else trial.request
            self.assertEqual(body["$_externalDataSources"], [])
            altered = {**body, "$_externalDataSources": [{}]}
            req = {**trial.request, "command": altered} if driver else altered
            plan = replace(h, steps=(*h.steps[:-3], replace(trial, request=req), *h.steps[-2:]))
            self.assertFalse(run.independent_tail(plan, len(plan.steps) - 2))
            with self.assertRaisesRegex(ValueError, "empty source list"):
                contract.validate([plan], rules, "client" if driver else "wire")
