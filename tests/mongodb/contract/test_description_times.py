from dataclasses import replace
import unittest

import driver
from mongo80 import description_times as model
from mongo80.terms import Long, Violation, check
from private_profiles import local_relation


class DescriptionTimes(unittest.TestCase):
    def test_paired_measurements_use_identical_hooks(self):
        programs = {plan.name: plan for plan in model.histories()}
        pairs = {k[:-4]: v for k, v in programs.items() if k.endswith("_261")}
        self.assertEqual(len(programs), 24)
        self.assertEqual(len(pairs), 4)
        for base, release in pairs.items():
            def entry(plan):
                return "library", None, plan, ()

            before = programs[base]
            self.assertEqual(local_relation(entry(before), entry(release)), "same local inputs and calls")
            init, read, end = release.steps
            changed = replace(read, request={**read.request, "rttFixture": {"sample": 0}})
            with self.assertRaisesRegex(ValueError, "different local call input"):
                local_relation(entry(before), entry(replace(release, steps=(init, changed, end))))
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_library("unused", replace(release, steps=(init, changed, end)))

    def test_disconnect_does_not_affect_either_new_measurement(self):
        programs = {p.name.removeprefix(model.PREFIX): p.steps[1] for p in model.histories()}
        for prior in (5, 80):
            for label, want in (("restart", 35), ("average", 30)):
                step = programs[f"{label}_{prior}"]
                data = step.request["rttFixture"]
                self.assertTrue(data["disconnect"])
                self.assertEqual(data["sample"], 35)
                self.assertEqual(step.expect.fields["value"], Long(want))

    def test_received_date_and_update_brackets(self):
        p = model.clocks("check", 1000, 12000, 70)
        call = p.steps[1]
        view = {"events": [], "returned": True, "start": Long(40), "before": Long(12040),
                "value": Long(12041), "after": Long(12042), "writtenMS": Long(1000)}
        check(call.expect, view, {})
        for field, value in (("before", 12039), ("value", 12039), ("value", 12043),
                             ("writtenMS", 1012), ("writtenMS", 1070)):
            with self.assertRaises(Violation):
                check(call.expect, {**view, field: Long(value)}, {})
