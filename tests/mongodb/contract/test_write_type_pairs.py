from copy import deepcopy
from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import fields, stable_client, write_option_pairs as cases
from mongo80.terms import Binary, Long, Violation, check, same_pattern


def readback(step, rows):
    ns = "contract." + step.request["find"]
    return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": rows}}


class WriteTypeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_complete_statement_and_command_tables(self):
        _, manual = ledger.options(self.raw)
        selected = {k: manual[k] for k in cases.WRITES}
        index = option_evidence.planned(selected, self.raw)
        self.assertEqual((index["cells"], index["distinct"]), (68, 68))
        self.assertEqual((len(self.raw), len(self.client)), (68, 68))
        self.assertEqual(index["totals"]["typePair"]["planned"], 63)
        for row in index["options"]:
            self.assertIn("accepted", row)
            if row["path"] == "comment":
                self.assertNotIn("invalidType", row)
                self.assertEqual(row["accepted"]["planned"], 2)
            else:
                self.assertEqual(row["typePair"]["planned"], 1)
                witness = row["typePair"]["example"]
                self.assertEqual((witness["step"], witness["control"]), (2, 4))

    def test_bad_container_does_not_supply_a_nested_option(self):
        for value in (3, Binary(b"wrong"), "text", {"q": {}}):
            self.assertEqual(fields.values({"updates": value}, "updates[].q"), [])
        self.assertEqual(fields.values({"updates": [{"q": 1}]}, "updates[].q"), [1])
        self.assertEqual(fields.values({"indexHints": {"ns": 1}}, "indexHints[].ns"), [1])

    def test_both_paths_replace_one_field_including_the_operation_discriminator(self):
        for raw, client in zip(self.raw, self.client, strict=True):
            self.assertEqual(client.name, "driver-" + raw.name)
            self.assertEqual(len(raw.steps), 5)
            self.assertNotEqual(raw.steps[0].request["insert"], client.steps[0].request["command"]["insert"])
            for step, call in zip(raw.steps, client.steps, strict=True):
                self.assertEqual(call.request["api"], "mongoc_database_command_simple")
                self.assertEqual(call.command, step.command)
                self.assertEqual(call.request["database"], step.request["$db"])
                self.assertEqual(call.expect.fields["success"], step.invalid_type is None)
                self.assertIn("client.option_pair", call.rules)
            path = raw.steps[1].invalid_type
            for first, control in ((raw.steps[1].request, raw.steps[3].request),
                                   (client.steps[1].request["command"], client.steps[3].request["command"])):
                if path:
                    self.assertTrue(option_evidence.only_change(first, control, path))
                    self.assertEqual(fields.values(first, path), [Binary(b"wrong")])
                    self.assertFalse(same_pattern(fields.values(first, path), fields.values(control, path)))
                else:
                    self.assertIsInstance(first["comment"], dict)
                    self.assertIsInstance(control["comment"], str)
            if path:
                error = {"ok": 0, "code": 14, "errmsg": "wrong type"}
                check(raw.steps[1].expect, error, {})
                for extra in ({"writeErrors": [{}]}, {"cursor": {}}, {"code": 0}, {"writeConcernError": {}}):
                    with self.assertRaises(Violation):
                        check(raw.steps[1].expect, {**error, **extra}, {})

    def test_readbacks_reject_partial_writes_and_missing_changes(self):
        for raw in self.raw:
            _, first, middle, control, final = raw.steps
            name = control.command
            path = first.invalid_type or "comment"
            change = {"k": 10}
            if path.endswith("arrayFilters"):
                change = {"v": [1, 2]}
            middle_rows = deepcopy(cases.ROWS)
            if path == "comment":
                if name == "insert":
                    middle_rows.append({"_id": 9, "k": 11})
                elif name == "delete":
                    middle_rows.pop()
                else:
                    middle_rows[1]["k"] = 10
            final_rows = deepcopy(middle_rows)
            if name == "insert" or path in ("ops[].insert", "ops[].document", "nsInfo[].encryptionInformation"):
                final_rows.insert(2, {"_id": 7, "k": 11})
            elif name == "delete" or path in ("ops[].delete", "remove"):
                del final_rows[0]
            else:
                final_rows[0].update(change)
            self.assertEqual(middle.command, "find")
            self.assertEqual(middle.request, final.request)
            self.assertEqual(middle.request["sort"], {"_id": 1})
            for step, rows, other in ((middle, middle_rows, final_rows), (final, final_rows, middle_rows)):
                check(step.expect, readback(step, rows), {})
                with self.assertRaises(Violation):
                    check(step.expect, readback(step, other), {})

    def test_atomic_projection_update_and_delete_images(self):
        for path, value in (("new", {**cases.ROWS[0], "k": 10}), ("remove", cases.ROWS[0]),
                            ("fields", {"_id": 1, "k": 9})):
            step = cases.history("findAndModify", path, driver=False).steps[3]
            status = {"n": 1, **({} if path == "remove" else {"updatedExisting": True})}
            actual = {"ok": 1, "value": value, "lastErrorObject": status}
            check(step.expect, actual, {})
            for invalid in ({"value": None}, {"lastErrorObject": {**status, "upserted": 1}}):
                with self.assertRaises(Violation):
                    check(step.expect, {**actual, **invalid}, {})

    def test_bulk_write_requires_correct_result_index_and_summary(self):
        for path in ("errorsOnly", "ops[].update", "ops[].insert", "ops[].delete"):
            step = cases.history("bulkWrite", path, driver=False).steps[3]
            count = {"nInserted": 0, "nDeleted": 0, "nMatched": 0, "nModified": 0,
                     "nUpserted": 0, "nErrors": 0}
            item = {"idx": 0, "ok": 1.0, "n": 1}
            if path == "ops[].insert":
                count["nInserted"] = 1
            elif path == "ops[].delete":
                count["nDeleted"] = 1
            else:
                count.update(nMatched=1, nModified=1)
                item["nModified"] = 1
            cursor = {"id": Long(0), "ns": "admin.$cmd.bulkWrite", "firstBatch": [] if path == "errorsOnly" else [item]}
            actual = {"ok": 1, **count, "cursor": cursor}
            check(step.expect, actual, {})
            for invalid in ({"nErrors": 1}, {"cursor": {**cursor, "firstBatch": [{**item, "idx": 1}]}},
                            {"cursor": {**cursor, "firstBatch": [item] if path == "errorsOnly" else []}}):
                with self.assertRaises(Violation):
                    check(step.expect, {**actual, **invalid}, {})

    def test_continuation_bound_to_frozen_requests_and_readbacks(self):
        for plans in (self.raw, self.client):
            plan = next(p for p in plans if p.name.endswith("ops_updateMods"))
            changed = replace(plan, steps=plan.steps[:4] + (plan.steps[2],))
            self.assertFalse(run.independent_tail(plan, 1))
            for index in (2, 3, 4):
                self.assertTrue(run.independent_tail(plan, index))
                self.assertFalse(run.independent_tail(changed, index))
