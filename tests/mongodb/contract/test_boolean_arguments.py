"""The finite public Boolean grammar keeps the BSON number widths distinct."""

from collections import Counter
import unittest

import ledger
import option_evidence
import sources
from mongo80 import boolean_arguments as cases, bson_types, idl_inputs, stable_client
from mongo80.terms import Number, same_pattern


class BooleanArguments(unittest.TestCase):
    def test_manual_fields_are_unambiguous_at_this_release(self):
        rows = sources.rows("declarations")
        types = {r["symbol"]: r for r in rows if "command" not in r}
        selected = {(r.get("command"), f["name"]): f for r in rows for f in r.get("fields", ())
                    if f["type"] == "optionalBool" and f["name"] in idl_inputs.PUBLIC_FLAGS}
        expected = {("find", k) for k in ("allowDiskUse", "allowPartialResults", "awaitData", "noCursorTimeout",
                                          "returnKey", "showRecordId", "singleBatch", "tailable")}
        expected.add(("aggregate", "allowDiskUse"))
        self.assertEqual(set(selected), expected)
        for field in selected.values():
            for value in cases.rejected():
                self.assertIs(idl_inputs.domain(field, value, types, {}), idl_inputs.Form.OUTSIDE)
            for value in (False, True):
                self.assertIs(idl_inputs.domain(field, value, types, {}), idl_inputs.Form.CHECKED)
        for value in (0, 1):
            for name, form in (("safeBool", idl_inputs.Form.CHECKED), ("optionalBool", idl_inputs.Form.CUSTOM)):
                self.assertIs(idl_inputs.domain({"type": name}, value, types, {}), form)

    def test_filtered_repairs_and_event_types(self):
        plans = list(cases.histories(driver=False))
        ledger.options(plans)
        self.assertEqual(len(plans), 9)
        clients = stable_client.ordinary(cases.histories(driver=True))
        expected = Counter({k: 1 for k in bson_types.CODES.values() if k != "bool"})
        expected.update({k: 2 for k in ("int", "long", "double", "decimal")})
        for raw, client in zip(plans, clients, strict=True):
            path = raw.steps[1].invalid_type
            self.assertEqual(client.name, "driver-" + raw.name)
            self.assertEqual(len(raw.steps), 31 + (path == "allowDiskUse"))
            self.assertEqual(len(client.steps), len(raw.steps))
            control = raw.steps[29]
            self.assertIs(control.request[path], False)
            malformed = raw.steps[1:29]
            self.assertEqual(Counter(bson_types.name(s.request[path]) for s in malformed), expected)
            for bad, call in zip(malformed, client.steps[1:29], strict=True):
                self.assertTrue(option_evidence.only_change(bad.request, control.request, path))
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                self.assertIs(call.expect.fields["success"], False)
                started = call.expect.fields["events"][0]["command"].fields
                self.assertTrue(same_pattern(started[path], bad.request[path]))
            if path == "allowDiskUse":
                self.assertIs(raw.steps[30].request[path], True)
                self.assertTrue(same_pattern(raw.steps[30].expect, control.expect))
            self.assertNotIn(path, raw.steps[-1].request)
            self.assertEqual(len(raw.steps[-1].expect.fields["cursor"].fields["firstBatch"]), 2)
