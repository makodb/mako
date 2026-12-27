from collections import Counter
from copy import deepcopy
from dataclasses import replace
import unittest

import driver
import lag_target
from mongo80 import lag_prose, request_metadata, uri_constraints as cases, uri_disclosure
from mongo80.terms import Decimal128, Long, Number, Violation, check


class OptionConstraints(unittest.TestCase):
    def test_every_pair_both_orders_case_and_boolean_variations(self):
        plans = list(cases.flags())
        self.assertEqual(len(plans), 90)
        seen = set()
        for plan in plans:
            step = plan.steps[0]
            args = step.request["uri"].split("?")[1].split("&")
            seen.add(tuple(args))
            keys = {item.split("=")[0].lower() for item in args}
            conflict = any({cases.KEYS[i].lower(), cases.KEYS[j].lower()} <= keys for i, j in cases.CONFLICTS)
            self.assertEqual(step.expect.fields["success"], not conflict)
            if conflict:
                self.assertEqual(len(plan.steps), 1)
                self.assertTrue(step.expect.fields["invalidArgument"])
            else:
                for item in args:
                    key, value = item.split("=")
                    self.assertIs(plan.steps[1].expect.fields["value"].fields[key.lower()], value == "true")
        self.assertEqual(len(seen), 90)

    def test_repeated_names_keep_the_incompatible_predictions(self):
        plans = {p.name.removeprefix(cases.PREFIX): p for p in cases.aliases()}
        self.assertEqual(len(plans), 20)
        for name, p in plans.items():
            if name.startswith("repeat_"):
                strict, = plans[name[7:]].steps
                self.assertEqual(strict.request, p.steps[0].request)
                self.assertTrue(p.steps[0].expect.fields["warned"])
                self.assertFalse(strict.expect.fields["success"])
                self.assertEqual(p.steps[1].expect.fields["value"], name[-1] == "1")
            else:
                self.assertEqual(p.steps[0].expect.fields["success"], name[-2] == name[-1])

    def test_direct_connection_validation_precedes_discovery(self):
        programs = list(cases.direct())
        self.assertEqual(len(programs), 6)
        bad = [p.name.removeprefix(cases.PREFIX) for p in programs if len(p.steps) == 1]
        self.assertEqual(bad, ["direct_two_1", "direct_srv_1"])
        p = programs[0]
        changed = replace(p.steps[0], request={**p.steps[0].request, "uri": "mongodb://localhost/"})
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_parser("unused", replace(p, steps=(changed, *p.steps[1:])))

    def test_uri_staleness_is_distinct_from_selection(self):
        programs = {p.name.removeprefix(cases.PREFIX): p.steps for p in cases.staleness()}
        for mode in ("default", "primary", "secondary"):
            for name in ("absent", "-1"):
                self.assertEqual(programs[f"lag_{mode}_{name}"][3].expect.fields["value"], -1)
            for value in (1, 89, 90, 120):
                steps = programs[f"lag_{mode}_{value}"]
                self.assertEqual(steps[0].expect.fields["success"], mode == "secondary")
                if mode == "secondary":
                    check(steps[3].expect, {"success": True, "events": [], "value": Long(value)}, {})
                    with self.assertRaises(Violation):
                        check(steps[3].expect, {"success": True, "events": [], "value": value}, {})
        for key in ("lag_warn_0", "lag_warn_-2"):
            self.assertTrue(programs[key][0].expect.fields["warned"])
            self.assertEqual(programs[key][3].expect.fields["value"], -1)

    def test_sensitive_controls_keep_sentinel_values_out_of_diagnostics(self):
        plans = list(uri_disclosure.sensitive())
        self.assertEqual(len({p.name for p in plans}), 16)
        for plan in plans:
            for step in plan.steps[1:3]:
                text = step.request["uri"].split("=", 1)[1].split("&")[0]
                warning = {"level": "warning", "text": text.swapcase()}
                result = {"accepted": True, "diagnostics": [warning]}
                with self.assertRaises(Violation):
                    check(step.expect, {"events": [], "result": result}, {})

    def test_router_staleness_score_all_alternatives(self):
        attempts = list(request_metadata.lag_formats())
        self.assertEqual(len(attempts), 8)
        successful = [p.steps[1] for p in attempts if p.steps[1].review]
        self.assertEqual({type(s.request["$readPreference"]["maxStalenessSeconds"]) for s in successful},
                         {float, Decimal128})
        for s in successful:
            reply = {"ok": 1, "cursor": {"id": Long(0), "ns": s.request["$db"] + ".rows",
                                         "firstBatch": request_metadata.ROWS}}
            check(s.expect, reply, {})
            with self.assertRaises(Violation):
                check(s.review.expect, reply, {})
            check(s.review.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
        samples = [s for p in request_metadata.wire_staleness() for s in p.steps if s.review]
        self.assertEqual(Counter(s.command for s in samples), {"count": 8, "find": 4})
        for s in samples:
            self.assertEqual(s.review.expect.fields["code"], Number(160, True))

    def test_lag_samples_link_measured_dates_and_frequency(self):
        ping, insert, *reads = lag_prose.histories()
        observed = [(p.name, 1, p.steps[0]) for p in (ping, insert, *reads)]
        samples = [{"history": insert.name, "sample": {"inserted": [1, 2], "datesMS": [3000, 5000],
                                                        "advanceMS": 2000}},
                   {"history": ping.name, "sample": {"ok": True, "intervalsUS": [500000, 500000]}}]
        self.assertEqual(lag_target.summarize(samples, observed), samples)
        for key, value, index in (("advanceMS", 1, 0), ("datesMS", [1, 10001], 0),
                                  ("intervalsUS", [500000, 249999], 1)):
            bad = deepcopy(samples)
            bad[index]["sample"][key] = value
            with self.assertRaises(ValueError):
                lag_target.summarize(bad, observed)
        with self.assertRaises(ValueError):
            lag_target.summarize(samples[:1], observed)
        for i, read in enumerate(reads):
            step = read.steps[0]
            cmd = {"find": "items", "filter": {}, "$readPreference": {"mode": "secondary"}}
            result = {"row": None, "starts": [{"databaseName": "lag_probe", "router": 1, "command": cmd}]}
            if i == 0:
                cmd["$readPreference"]["maxStalenessSeconds"] = Long(120)
            check(step.expect, result, {})
            cmd["$readPreference"]["maxStalenessSeconds"] = 120.0
            with self.assertRaises(Violation):
                check(step.expect, result, {})
