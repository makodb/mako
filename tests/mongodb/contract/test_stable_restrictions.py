from dataclasses import replace
import unittest

import contract
from mongo80 import certificate_users, prepared
from mongo80.terms import ok
import sources
import stable_fields
import stable_report
import stable_restrictions as limits


class StableDispositions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("declarations")
        cls.programs = {p.name: ("all", p) for module in contract.API_OPTIONS for driver in (False, True)
                        for p in module.histories(driver=driver)}
        for p in (certificate_users.versioned(), prepared.case("commit")):
            cls.programs[p.name] = ("all", p)
        cls.sites = stable_fields.collect(cls.programs, cls.rows, set())["sites"]

    def test_every_declaration_has_a_disposition(self):
        data = limits.validate(self.programs, self.rows, self.sites, set())
        fields, _ = stable_fields.inventory(self.rows)
        result = stable_report.summary({**data, "fields": fields, "sites": [
            {**s, "complete": True} for s in self.sites]})
        self.assertEqual(result["local"]["planned"], 212)
        self.assertEqual(result["generic"]["planned"], 20)
        self.assertEqual(result["restricted"]["fields"], 20)
        self.assertEqual(result["restricted"]["ancestors"], 15)
        self.assertEqual(result["restricted"]["complete"], result["restricted"]["uniqueProbes"])
        self.assertEqual(set(range(len(fields))),
                         {i for s in self.sites for i in s["fields"]} | {r["field"] for r in data["restrictions"]})

    def test_an_unassigned_or_falsely_credited_field_is_rejected(self):
        altered = [s for s in self.sites if s["command"] != "authenticate"]
        with self.assertRaisesRegex(ValueError, "authenticate"):
            limits.evidence(self.rows, altered, self.programs, set())
        fields, _ = stable_fields.inventory(self.rows)
        i = next(i for i, f in enumerate(fields) if (f["command"], f["path"]) == ("create", "temp"))
        extra = {**self.sites[0], "history": "invented", "fields": [i]}
        with self.assertRaisesRegex(ValueError, "create.temp"):
            limits.evidence(self.rows, [*self.sites, extra], self.programs, set())

    def test_rejection_and_control_verdicts_are_independent(self):
        name = limits.RESTRICTED + "enabled"
        missed = {(name, 4), (limits.PREPARED, 7)}
        sites = stable_fields.collect(self.programs, self.rows, missed)["sites"]
        data = limits.validate(self.programs, self.rows, sites, missed)
        proof, = (p for r in data["restrictions"] for p in r["probes"] if p["history"] == name)
        self.assertTrue(proof["trialPassed"])
        self.assertFalse(proof["controlPassed"])
        self.assertFalse(proof["complete"])
        self.assertFalse(data["prepared"]["passed"])
        with self.assertRaisesRegex(ValueError, "result mismatch"):
            limits.reconcile(data, self.rows, sites, set(self.programs), set())

    def test_replacing_the_timestamp_error_invalidates_the_audit(self):
        name = limits.RESTRICTED + "zero"
        suite, h = self.programs[name]
        steps = list(h.steps)
        steps[5] = replace(steps[5], expect=ok())
        plans = {**self.programs, name: (suite, replace(h, steps=tuple(steps)))}
        with self.assertRaisesRegex(ValueError, "wrong rejection"):
            limits.validate(plans, self.rows, self.sites, set())
