"""Check the precise optional Boolean examples on both wire and monitored paths."""

import unittest

import ledger
import sources
from mongo80 import declared_booleans as cases, idl_inputs
from mongo80.terms import Binary, Long, Number, Undefined


class DeclaredBooleans(unittest.TestCase):
    def test_metric_and_forwarded_controls_retain_the_same_target(self):
        from mongo80 import cursor_metrics as metrics, split_aggregates as split
        seen = set()
        for plan in (*metrics.histories(), *split.histories()):
            control = plan.steps[-1]
            wrong = [s for s in plan.steps if {"declaration.stats_flag", "declaration.split_flags"}.intersection(s.rules)]
            for i, bad in enumerate(wrong):
                path, = [k for k in bad.request if bad.request[k] != control.request[k]]
                self.assertIs(type(control.request[path]), bool)
                self.assertEqual(bad.request, {**control.request, path: (None, Undefined(), "abc")[i % 3]})
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                seen.add((control.command, path))
                if control.command == "getMore":
                    self.assertEqual(bad.request["getMore"], control.request["getMore"])
                    batch = control.expect.fields["cursor"].fields
                    self.assertEqual(len(batch["nextBatch"]), 4)
                    self.assertIn("metrics", batch)
        self.assertEqual(seen, {("aggregate", k) for k in (split.ORIGIN, split.MERGE, split.BROADCAST, split.HYBRID)}
                         | {(op, metrics.FEATURE) for op in ("find", "aggregate", "getMore")})

    def test_optional_boolean_remains_distinct_from_an_unrestricted_element(self):
        types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}
        self.assertEqual(types["optionalBool"]["bson"], ["any"])
        form = idl_inputs.Form
        for kind, values in ((form.CHECKED, (True, False)),
                             (form.OUTSIDE, (None, Undefined(), "abc", "other", Binary(b"wrong"), {}, [])),
                             (form.CUSTOM, (0, 1, Long(0), 0.0))):
            for value in values:
                result = idl_inputs.domain({"type": "optionalBool"}, value, types, {})
                self.assertIs(result, kind)
                self.assertIs(idl_inputs.domain({"type": "IDLAnyType"}, value, types, {}), form.CHECKED)

    def test_exact_read_fields_and_monitoring(self):
        raw = list(cases.histories(driver=False))
        clients = list(cases.histories(driver=True))
        self.assertEqual(len(raw), 21)
        ledger.options(raw)
        pairs = [(command, field) for command, fields in cases.READS.items() for field in fields]
        for (command, field), plan, client in zip(pairs, raw, clients, strict=True):
            self.assertEqual(client.name, "driver-" + plan.name)
            first = 2 if command == "collStats" else 1
            valid = plan.steps[first + 3]
            self.assertIs(type(valid.request[field]), bool)
            for i, value in enumerate((None, Undefined(), "abc"), first):
                bad = plan.steps[i]
                self.assertEqual(bad.request, {**valid.request, field: value})
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                call = client.steps[i]
                self.assertEqual(call.request["command"][field], value)
                self.assertIs(call.expect.fields["success"], False)
            self.assertNotIn(field, plan.steps[-1].request)
