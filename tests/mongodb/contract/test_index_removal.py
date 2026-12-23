from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from mongo80 import catalog, index_removal as model, owner_indexes, owners
from mongo80.terms import Long, Unsupported, Violation, check


class ReadyIndexRemovalTests(unittest.TestCase):
    def test_selector_is_resolved_before_any_index_changes(self):
        before = {**catalog.primary(), **{i.name: i.specification() for i in model.INDEXES}}
        snapshot = deepcopy(before)
        for case, selector in model.SELECTIONS.items():
            after, result = catalog.remove_indexes(before, selector, set())
            denied = case in ("primary", "missing", "star", "last")
            check(result, {"ok": 0, "code": 27, "errmsg": "absent"} if denied else {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(result, {"ok": 1 if denied else 0}, {})
            self.assertEqual(before, snapshot)
            secondary = set(after) - {"_id_"}
            self.assertIn("_id_", after)
            if denied:
                self.assertEqual(after, before)
            elif case in ("name", "pattern"):
                self.assertEqual(secondary, {"labels"})
            elif case in ("one", "restart"):
                self.assertEqual(secondary, {"rank_asc"})
            else:
                self.assertEqual(secondary, set())
        for invalid in ([], [1], ["", "labels"], ["labels", "labels"], {"rank": True}, {"rank": 1, "label": 1}):
            with self.assertRaises(Unsupported):
                catalog.remove_indexes(before, invalid, set())

    def test_array_failure_does_not_become_scalar_wildcard(self):
        for case in ("missing", "primary"):
            plan = next(p for p in model.standalone() if p.name.endswith("_" + case))
            self.assertEqual(plan.steps[3].expect, plan.steps[5].expect)
            self.assertEqual(plan.steps[4].request["index"], model.SELECTIONS[case])
            with self.assertRaises(Violation):
                check(plan.steps[4].expect, {"ok": 1}, {})
        all_indexes = next(p for p in model.standalone() if p.name.endswith("_all"))
        self.assertNotEqual(all_indexes.steps[3].expect, all_indexes.steps[5].expect)

    def test_array_with_star_has_consistent_command_and_catalog_outcomes(self):
        for plan in model.standalone():
            if not plan.name.endswith(("_star", "_last")):
                continue
            drop, listing = plan.steps[4:6]
            self.assertEqual(listing.review.expect, plan.steps[3].expect)
            self.assertEqual(drop.review.rule, model.MIXED)
            full = [{"name": "_id_", "key": {"_id": 1}, "v": 2},
                    *[dict(i.specification(), v=2) for i in model.INDEXES]]
            def result(rows):
                return {"ok": 1, "cursor": {"id": Long(0), "ns": listing.request["$db"] + ".items",
                                             "firstBatch": rows}}
            error = {"ok": 0, "code": 27, "errmsg": "absent"}
            check(drop.review.expect, error, {})
            with self.assertRaises(Violation):
                check(drop.review.expect, {"ok": 1}, {})
            for status, after, inconsistent in ((error, full, full[:1]), ({"ok": 1}, full[:1], full)):
                env = {}
                check(drop.expect, status, env)
                check(listing.expect, result(after), env)
                for wrong in (inconsistent, full[:2], [], full[1:]):
                    with self.assertRaises(Violation):
                        check(listing.expect, result(wrong), env)
            with self.assertRaises(Violation):
                check(drop.expect, {"ok": 0, "code": 13, "errmsg": "denied"}, {})

    def test_routed_removals_check_both_members_and_consistency(self):
        for plan in (*model.histories(), model.recovery()):
            i, = [i for i, step in enumerate(plan.steps) if model.DROP in step.rules]
            self.assertTrue(plan.steps[i+1].on_member)
            self.assertIs(type(plan.steps[i+2]), owners.DataStep)
            self.assertIn(owner_indexes.LIST, plan.steps[i+3].rules)
            self.assertEqual(plan.steps[i+1].expect, plan.steps[i+2].expect)
            self.assertEqual(plan.steps[i+2].expect, plan.steps[i+3].expect)
            self.assertTrue(plan.steps[i+4].request["checkIndexes"])
            altered = replace(plan, steps=plan.steps[:i+2] + plan.steps[i+3:])
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([altered], contract.rulebook())
        restart = model.recovery()
        reopen, = [i for i, s in enumerate(restart.steps) if s.reopen_before]
        self.assertEqual(restart.steps[reopen].preserve, ("partitionId",))
        self.assertTrue(any(owner_indexes.LIST in s.rules for s in restart.steps[reopen:]))

    def test_c_client_requires_the_remaining_index_cursor(self):
        plan = model.client()
        a, after, b, last = [s for s in plan.steps if model.CALL in s.rules]
        self.assertEqual([s.request["index"] for s in (a, b)], ["rank_asc", "*"])
        self.assertEqual([s.request["database"] for s in (a, after, b, last)], ["route_owner_drop_client"] * 4)
        self.assertEqual(len(after.expect.fields["rows"].members), 2)
        self.assertEqual(len(last.expect.fields["rows"].members), 1)
        self.assertEqual(plan.steps[-1].command, "find")
