import unittest

from mongo80 import key_vault as v, vault_rotation as r, vault_writes as w
from mongo80.terms import Binary, Violation, check
import conditional
import published_kms_rotation as audit
import sources


class RotationTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("vault_keys")

    def test_all_conditional_cases(self):
        rows = [row for row in sources.rows("conditional") if row["model"] == "kms_rotation"]
        self.assertEqual(rows, list(audit.cases(self.inputs)))
        self.assertEqual(len(rows), 17)
        self.assertEqual(sum(len(list(conditional.operation_sites(row))) for row in rows), 66)
        self.assertCountEqual([p.name for p in r.histories(self.inputs)],
                              [item["explicitHistory"] for item in rows if item.get("explicitCheck") == "rewrap"])
        for row in rows:
            op = row["operations"][0]
            events = row["expectEvents"][0]["events"]
            if "expectError" in op:
                self.assertEqual(len(events), 1)
                self.assertEqual(events[0]["commandStartedEvent"]["commandName"], "find")
            else:
                result = op["expectResult"]["bulkWriteResult"]
                updates = events[1]["commandStartedEvent"]["command"]["updates"]
                self.assertEqual(result["modifiedCount"], len(updates))
                self.assertEqual(result["matchedCount"], len(updates))

    def test_current_provider_keeps_all_original_ids_and_master_keys(self):
        case = audit.Case(w.REWRAP, 7)
        docs = self.inputs[0][w.REWRAP]
        rewrap, read = case.test(docs)["operations"]
        self.assertEqual(rewrap["arguments"], {"filter": {}})
        self.assertEqual(len(read["expectResult"]), 6)
        for after, before in zip(read["expectResult"], sorted(docs, key=lambda d: d[v.NAMES][0]), strict=True):
            self.assertEqual(after, {"_id": before["_id"], "masterKey": before["masterKey"]})
        named = self.inputs[0][w.NAMED]
        self.assertEqual(audit.Case(w.NAMED, 6).selected(named), [named[0]])
        self.assertEqual(audit.Case(w.NAMED, 0).selected(named), named[1:])

    def test_key_binding_is_by_selector(self):
        plan = r.program(self.inputs, missing=False)
        call, = [s for s in plan.steps if r.CURRENT in s.rules]
        self.assertNotIn("provider", call.request)
        pattern = call.expect.fields["events"][-1]["command"].fields["updates"]
        rows = []
        for i, member in enumerate(pattern.statements):
            values = member.fields
            update = values["u"]
            data = {**update["$set"], "keyMaterial": Binary(bytes([i + 1]))}
            rows.append({"q": values["q"], "u": {**update, "$set": data}})
        bindings = {}
        check(pattern, rows[::-1], bindings)
        self.assertEqual(bindings, {"wrapped0": Binary(bytes([1])), "wrapped1": Binary(bytes([2]))})
        for bad in ([rows[0], rows[0]], rows[:1], [rows[0], dict(rows[1], q={})]):
            with self.assertRaises(Violation):
                check(pattern, bad, {})

    def test_failed_rewrap_keeps_all_original_fields(self):
        plan = r.program(self.inputs, missing=True)
        call, = [s for s in plan.steps if r.NO_PROVIDER in s.rules]
        self.assertEqual([ev["name"] for ev in call.expect.fields["events"]], ["find"])
        fill, = [s.request["command"]["documents"] for s in plan.steps if s.command == "insert"]
        final, = [s for s in plan.steps if r.FINAL in s.rules and s.request["api"].endswith("command_simple")]
        pattern = final.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
        check(pattern, fill, {})
        with self.assertRaises(Violation):
            check(pattern, [dict(fill[0], keyMaterial=Binary(b"different")), fill[1]], {})
