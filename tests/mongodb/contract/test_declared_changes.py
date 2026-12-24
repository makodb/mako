"""Shape and state invariants for the collMod declaration examples."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
from mongo80 import declared_changes as changes, fields, stable_client
from mongo80.terms import Binary, Number, Violation, check, same_pattern


def check_pair(plan):
    rejected, = (i for i, step in enumerate(plan.steps) if "declaration.change_type" in step.rules)
    return plan.steps[rejected - 1:rejected + 4]


class DeclaredChanges(unittest.TestCase):
    def test_syntax_mismatches_cannot_supply_positive_coverage(self):
        plans = list(changes.histories(driver=False))
        totals, _ = ledger.options(plans, "collMod")
        self.assertEqual(totals["syntaxPathsWithRejection"], 21)
        self.assertEqual(totals["syntaxInvalidOccurrences"], 21)
        plan = changes.history("index.name", driver=False)
        _, invalid, _, valid, _ = check_pair(plan)
        _, pages = ledger.options([replace(plan, steps=(invalid,))], "collMod")
        slots = {row["path"]: row for row in pages["collMod"]["syntax"]["inputs"]}
        self.assertEqual(slots["index.name"]["status"], "open")
        self.assertEqual(slots["index.name"]["occurrences"], 0)
        self.assertEqual(slots["index.name"]["invalidOccurrences"], 1)
        self.assertEqual(slots["index.hidden"]["occurrences"], 1)
        for wrong in (replace(invalid, invalid_type=None), replace(invalid, request=valid.request),
                      replace(invalid, invalid_type="index.hidden"), replace(invalid, expect=valid.expect)):
            with self.assertRaises(ValueError):
                ledger.options([replace(plan, steps=(wrong,))], "collMod")

    def test_one_field_and_matching_independent_reads(self):
        self.assertEqual(len(set(changes.FIELDS)), 23)
        for field in changes.FIELDS:
            with self.subTest(field=field):
                raw = changes.history(field, driver=False)
                before, bad, unchanged, good, after = check_pair(raw)
                self.assertEqual(bad.command, "collMod")
                self.assertTrue(same_pattern(before, unchanged))
                self.assertTrue(same_pattern(before.request, after.request))
                self.assertEqual(same_pattern(before.expect, after.expect), field == "dryRun")
                self.assertEqual(before.command, "listIndexes" if field in changes.INDEX_FIELDS else
                                 "find" if field in ("pipeline", "viewOn") else
                                 "aggregate" if field == changes.MIXED else "listCollections")
                self.assertEqual(list(fields.values(bad.request, field)), [Binary(b"wrong")])
                self.assertTrue(option_evidence.only_change(bad.request, good.request, field))
                self.assertEqual(good.expect.fields["ok"], Number(1))
                self.assertTrue(all(len(step.request["$db"].encode()) < 64 for step in raw.steps))

    def test_unique_conversion_and_dry_run(self):
        primary = {**changes.catalog.PRIMARY, "v": 2}
        base = {**changes.INDEX, "v": 2}
        prepared = {**base, "prepareUnique": True}
        unique = {**base, "unique": True}
        for field, before, after in (("index.unique", prepared, unique), ("dryRun", prepared, prepared),
                                     ("index.prepareUnique", base, prepared), ("index.forceNonUnique", unique, base)):
            plan = changes.history(field, driver=False)
            for step, doc in zip(check_pair(plan)[::2], (before, before, after), strict=True):
                pattern = step.expect.fields["cursor"].fields["firstBatch"]
                check(pattern, [primary, doc], {})
                with self.assertRaises(Violation):
                    check(pattern, [primary, {**doc, "hidden": True}], {})

    def test_original_view_rows_and_selected_source_are_observable(self):
        for field, identity in (("pipeline", 1), ("viewOn", 2)):
            plan = changes.history(field, driver=False)
            old, _, same, _, new = check_pair(plan)
            self.assertEqual(old.request, same.request)
            rows = same.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(len(rows), 2)
            self.assertEqual(new.expect.fields["cursor"].fields["firstBatch"], [rows[identity - 1]])
            self.assertEqual(plan.steps[-1].command, "listCollections")

    def test_driver_preserves_the_pair(self):
        plans = changes.histories(driver=True)
        clients = stable_client.ordinary(plans)
        for field, client in zip(changes.FIELDS, clients, strict=True):
            step, = (i for i, call in enumerate(client.steps) if not call.expect.fields["success"])
            bad, good = client.steps[step:step + 3:2]
            self.assertTrue(option_evidence.only_change(bad.request["command"], good.request["command"], field))
            error = bad.expect.fields["error"].fields["code"]
            self.assertEqual(error.name, bad.expect.fields["reply"].fields["code"].name)
            for call in (bad, good):
                observed = call.expect.fields["events"][0]["command"].fields
                self.assertEqual("$readPreference" in observed, field.startswith(changes.IMAGES))
                self.assertNotIn("$readPreference", call.request["command"])
