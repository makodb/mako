"""Compare API-strict count exclusions with unchanged results and schema diagnostics."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import api_count_controls as m, api_read_fields as fields, stable, stable_client
from mongo80.terms import Violation, check, same_pattern


class CountFieldControls(unittest.TestCase):
    def test_four_fields_keep_the_original_error(self):
        for driver in (False, True):
            for key in fields.FIELDS["count"]:
                trial = fields.history("count", key, driver=driver).steps[-3]
                main, second = trial.expect, trial.review.expect
                if driver:
                    self.assertTrue(same_pattern(main.fields["events"], second.fields["events"]))
                    main, second = main.fields["reply"], second.fields["reply"]
                self.assertEqual(main.fields["code"], 323)
                if key == "encryptionInformation":
                    check(second, {"ok": 0., "code": 6371205, "errmsg": "missing"}, {})
                    with self.assertRaises(Violation):
                        check(second, {"ok": 0., "code": 323, "errmsg": "strict"}, {})
                else:
                    check(second, {"ok": 1., "n": 1}, {})
                    with self.assertRaises(Violation):
                        check(second, {"ok": 1., "n": 2}, {})

    def test_filtered_counts_and_original_state(self):
        for plan in m.histories(driver=False):
            steps = plan.steps
            _, before, *options, after, count, read = steps
            self.assertEqual(before.request, after.request)
            check(before.expect, {"ok": 1, "n": 2}, {})
            check(count.expect, {"ok": 1, "n": 3}, {})
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], m.ROWS)
            for option in options:
                self.assertTrue(run.independent_tail(plan, 3))
                self.assertFalse(run.independent_tail(replace(plan, steps=steps[:-1]), 3))
                if "encryptionInformation" in option.request:
                    self.assertEqual(option.expect.fields["code"], fields.SCHEMA_ERROR)
                else:
                    self.assertTrue(same_pattern(before.expect, option.expect))

    def test_api_options_only_on_driver_events(self):
        rules = contract.rulebook()
        for driver in (False, True):
            plans = list(m.histories(driver=driver))
            self.assertEqual(len(plans), 22)
            used = {k for p in plans for s in p.steps for k in s.rules}
            contract.validate(plans, {k: rules[k] for k in used}, "client" if driver else "wire")
            if not driver:
                continue
            for plan in plans:
                setting = plan.name.removeprefix("driver-" + m.PREFIX).split("_")[0]
                opts = stable_client.api_fields(m.CONFIGS[setting])
                for step in plan.steps:
                    if step.command is None:
                        self.assertEqual(step.request["serverApi"], m.CONFIGS[setting])
                        continue
                    self.assertFalse(set(stable.API_KEYS) & step.request["command"].keys())
                    event, = step.expect.fields["events"]
                    body = event["command"]
                    self.assertEqual({k: v for k, v in body.fields.items() if k in stable.API_KEYS}, opts.fields)
                    self.assertTrue(set(opts.absent).issubset(body.absent))
