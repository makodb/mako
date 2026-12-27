"""Position, shape identity and postcondition checks for query options."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import shape_option_pairs as cases, stable_client
from mongo80.terms import Binary, Bind, Number, Ref, same_pattern


class ShapeOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_all_listed_paths_and_independent_pairs(self):
        _, manual = ledger.options(self.raw)
        names = (*cases.COMMANDS, "planCacheListFilters", "setQuerySettings")
        index = option_evidence.planned({name: manual[name] for name in names}, self.raw)
        self.assertEqual((index["cells"], index["distinct"]), (24, 24))
        self.assertEqual(index["totals"]["accepted"]["planned"], 24)
        self.assertEqual(index["totals"]["typePair"]["planned"], 19)
        self.assertEqual(index["totals"]["valuePair"]["planned"], 5)
        for row in index["options"]:
            path = row["path"]
            with self.subTest(command=row["command"], path=path):
                self.assertEqual("typePair" in row, path not in ("settings.comment", "comment"))
                self.assertEqual("valuePair" in row, path in ("query", "settings.queryFramework", "settings.reject"))

    def test_unrelated_filter_survives_all_controls(self):
        for plan in self.raw:
            if plan.profile != "standalone" or plan.name.endswith("missing_query"):
                continue
            bad, before, success, after, empty = plan.steps[-5:]
            self.assertEqual((bad.command, bad.expect.fields["ok"]), (success.command, Number(0)))
            self.assertEqual(before.request, after.request)
            initial = before.expect.fields["filters"].members
            final = after.expect.fields["filters"].members
            self.assertEqual(len(initial), 2)
            self.assertTrue(same_pattern(initial[0], final[0]))
            self.assertEqual(len(final), 1 if success.command == "planCacheClearFilters" else 2)
            self.assertEqual(same_pattern(initial, final), success.command == "planCacheClear")
            self.assertEqual(empty.expect.fields["cursor"].fields["firstBatch"], [])

    def test_unbound_operators_and_absent_queries(self):
        for plan in self.raw:
            if plan.name.endswith("_predicate"):
                bad = plan.steps[4]
                self.assertIsNone(bad.invalid_type)
                if bad.command == "planCacheClear":
                    self.assertEqual(bad.expect.fields["code"], 2)
                else:
                    self.assertIn("$expr", bad.request["query"])
            if plan.name.endswith("_missing_query"):
                for step in (plan.steps[3], plan.steps[7]):
                    self.assertNotIn("query", step.request)
                    self.assertEqual(step.expect.fields["code"], 2)

    def test_rollback_hash_and_later_execution(self):
        for plan in self.raw:
            if plan.profile != "replica":
                continue
            bad, before, good, debug, first, removal, after, restored = plan.steps[2:]
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertEqual(before.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertTrue(same_pattern(before, after))
            binding = good.expect.fields["queryShapeHash"]
            self.assertIs(type(binding), Bind)
            listing, = debug.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(listing.fields["queryShapeHash"].name, binding.name)
            self.assertEqual(first.request, restored.request)
            self.assertEqual(restored.expect.fields["ok"], Number(1))
            self.assertEqual(removal.command, "removeQuerySettings")
            self.assertEqual(first.expect.fields["ok"] == Number(0), "reject" in plan.name)
            self.assertFalse(cases.independent(plan, 5))

    def test_reject_the_entire_hint_before_testing_the_valid_array(self):
        for plans in (self.raw, self.client):
            case, = (p for p in plans if p.name.endswith("_setQuerySettings_indexHints"))
            first, good = [s.request.get("command", s.request) for s in case.steps
                           if s.command == "setQuerySettings"]
            self.assertIs(type(good["settings"]["indexHints"]), list)
            self.assertEqual(first, {**good, "settings": {**good["settings"], "indexHints": Binary(b"wrong")}})

    def test_mismatched_settings_and_blocked_reads_bind_different_reply_codes(self):
        plan, = (p for p in self.client if p.name.endswith("setQuerySettings_reject"))
        names = []
        for call in plan.steps:
            self.assertIn("client.option_direct", call.rules)
            event, = call.expect.fields["events"]
            self.assertEqual(event["command"].fields["$readPreference"], {"mode": "primaryPreferred"})
            self.assertNotIn("$readPreference", call.request["command"])
            if not call.expect.fields["success"]:
                code = call.expect.fields["reply"].fields["code"]
                self.assertIs(type(code), Bind)
                self.assertEqual(call.expect.fields["error"].fields["code"], Ref(code.name))
                names.append(code.name)
        self.assertEqual(len(set(names)), 2)
        self.assertTrue(run.independent_tail(plan, 3))
        self.assertFalse(run.independent_tail(plan, 5))
        self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 3))
