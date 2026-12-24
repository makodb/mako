from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import catalog_option_pairs as cases, stable_client
from mongo80.terms import Binary, Violation, check, same_pattern


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class CatalogTypeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_all_collection_and_database_tables(self):
        _, manual = ledger.options(self.raw)
        scope = ("create", "listCollections", "listDatabases", "drop", "dropDatabase", "renameCollection")
        index = option_evidence.planned({k: manual[k] for k in scope}, self.raw)
        self.assertEqual((index["cells"], index["distinct"]), (38, 38))
        self.assertEqual(index["totals"]["typePair"]["planned"], 32)
        for row in index["options"]:
            if row["path"] == "comment":
                self.assertEqual(row["accepted"]["planned"], 2)
                self.assertNotIn("invalidType", row)
            else:
                self.assertEqual(row["typePair"]["planned"], 1)

    def test_c_database_calls_preserve_each_typed_rejection_and_control(self):
        self.assertEqual(len(self.raw), 38)
        for plan, client in zip(self.raw, self.client, strict=True):
            self.assertEqual(client.profile, plan.profile)
            self.assertNotEqual(plan.steps[0].request["$db"], client.steps[0].request["database"])
            for step, call in zip(plan.steps, client.steps, strict=True):
                self.assertEqual(call.command, step.command)
                self.assertIn("client.catalog_pair", call.rules)
                self.assertEqual(call.expect.fields["success"], step.invalid_type is None)
                if step.command == "dropDatabase":
                    self.assertTrue(step.request["$db"].startswith("w_catalog_type_dropDatabase_"))
                    self.assertTrue(call.request["database"].startswith("c_catalog_type_dropDatabase_"))
                if step.invalid_type is None:
                    continue
                bad = call.request["command"]
                self.assertTrue(any(option_evidence.only_change(bad, other.request["command"], step.invalid_type)
                                    for other in client.steps if other.command == step.command
                                    and other.expect.fields["success"]))

    def test_create_rejection_leaves_no_target_then_valid_options_are_observable(self):
        for key in cases.CREATE:
            plan = cases.history("create", key, driver=False)
            seed, attempt, absent, control, listing, read, *rest = plan.steps
            self.assertEqual(seed.request["insert"], cases.SOURCE)
            self.assertEqual(read.request["find"], cases.SOURCE)
            self.assertEqual(bool(rest), key in ("viewOn", "pipeline"))
            if key == "comment":
                self.assertIn("comment", attempt.request)
                self.assertNotEqual(attempt.request["create"], control.request["create"])
            else:
                self.assertEqual(batch(absent), [])
                with self.assertRaises(Violation):
                    check(batch(listing), [], {})
                self.assertTrue(same_pattern(absent.request, listing.request))
            self.assertEqual(plan.profile == "replica", key in ("changeStreamPreAndPostImages", "encryptedFields"))
        plan = cases.history("create", "timeseries.bucketMaxSpanSeconds", driver=False)
        malformed = plan.steps[1].request["timeseries"]
        self.assertIsInstance(malformed["bucketMaxSpanSeconds"], Binary)
        self.assertEqual(malformed["bucketRoundingSeconds"], 3600)
        options = {"timeseries": {"timeField": "time", "bucketRoundingSeconds": 3600, "bucketMaxSpanSeconds": 3600}}
        entry = {"name": "records", "type": "timeseries", "options": options}
        expected = batch(plan.steps[4])
        check(expected, [entry], {})
        for change in ({"type": "collection"}, {"options": {**options, "writeConcern": {"w": 1}}},
                       {"options": {"timeseries": {**options["timeseries"], "bucketMaxSpanSeconds": 3599}}}):
            with self.assertRaises(Violation):
                check(expected, [{**entry, **change}], {})

    def test_rename_preserves_identity_and_refuses_unseen_bindings(self):
        plan = cases.history("renameCollection", "dropTarget", driver=False)
        seed, initial, other, first, middle, source, target, valid, gone, after, final = plan.steps
        self.assertEqual(batch(gone), [])
        self.assertNotEqual(seed.request["insert"], other.request["insert"])
        self.assertTrue(valid.request["dropTarget"])
        self.assertTrue(option_evidence.only_change(first.request, valid.request, "dropTarget"))
        self.assertEqual(batch(final), batch(source))
        self.assertNotEqual(batch(final), batch(target))
        env = {}
        uid = Binary(bytes(range(16)), 4)
        row = {"name": "base", "type": "collection", "info": {"uuid": uid}}
        check(batch(initial), [row], env)
        check(batch(middle), [row], env)
        check(batch(after), [{**row, "name": "records"}], env)
        with self.assertRaises(Violation):
            check(batch(after), [{**row, "name": "records", "info": {"uuid": Binary(bytes(16), 4)}}], env)
        self.assertFalse(run.independent_tail(plan, 2))
        self.assertFalse(run.independent_tail(plan, 3))
        self.assertTrue(run.independent_tail(plan, 4))
        self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 4))

    def test_drop_concern_rejection_checks_names_and_rows_before_removal(self):
        for command in ("drop", "dropDatabase"):
            seed, attempt, present, read, control, gone = cases.history(command, "writeConcern", driver=False).steps
            self.assertTrue(option_evidence.only_change(control.request, attempt.request, "writeConcern"))
            self.assertEqual(present.request, gone.request)
            self.assertEqual(batch(read), seed.request["documents"])
            self.assertFalse(same_pattern(present.expect, gone.expect))
            self.assertEqual(gone.command, "listCollections" if command == "drop" else "listDatabases")
