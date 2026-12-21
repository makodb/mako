import unittest

from mongo80 import plan_cache
from mongo80.terms import Unsupported, Violation, check


class PlanCacheTests(unittest.TestCase):
    def test_scalar_values_do_not_partition_filters(self):
        key = plan_cache.key_of
        q = {"query": {"x": 1}}
        self.assertEqual(key(q), key({"query": {"x": 9}}))
        shapes = [q, {"query": {"x": {"$gt": 1}}}, {"query": {"y": 1}},
                  {**q, "collation": {"locale": "fr"}}, {**q, "sort": {"y": 1}},
                  {**q, "sort": {"y": -1}}, {**q, "projection": {"y": 1}}]
        self.assertEqual(len(set(map(key, shapes))), len(shapes))
        for bad in ({"query": {"x": True}}, {"query": {"x": 1, "y": 2}}, {**q, "sort": {"y": True}},
                    {**q, "collation": {"locale": "unknown"}}):
            with self.assertRaises(Unsupported):
                key(bad)

    def test_clear_plans_does_not_delete_replaced_filter(self):
        c = plan_cache.Cache("unit")
        shape = {"query": {"x": 1}}
        c.set(shape, [{"x": 1}])
        shape["query"]["x"] = 3
        c.set(shape, ["by_y"])
        c.clear(plans=True)
        c.inventory()
        expected = c.finish().steps[-1].expect
        row = {**shape, "indexes": ["by_y"]}
        check(expected, {"ok": 1, "filters": [row]}, {})
        for bad in ([], [row, row], [{**row, "query": {"x": 1}}], [{**row, "indexes": [{"x": 1}]}]):
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "filters": bad}, {})
        c.clear({"query": {"x": 2}})
        self.assertFalse(c.filters)

    def test_locale_defaults_are_optional_and_checked(self):
        shape = {"query": {"x": 1}, "collation": {"locale": "fr"}}
        entry = plan_cache.listed(shape, ["by_x"])
        doc = {**shape, "indexes": ["by_x"]}
        check(entry, doc, {})
        expanded = {"locale": "fr", "strength": 3, "caseLevel": False, "backwards": False}
        check(entry, {**doc, "collation": expanded}, {})
        for invalid in ({"locale": "fr_CA"}, {"strength": 1}, {"backwards": True}, {"caseLevel": 0},
                        {"alternate": "shifted"}, {"maxVariable": "space"}, {"numericOrdering": True}):
            with self.assertRaises(Violation):
                check(entry, {**doc, "collation": {**expanded, **invalid}}, {})

    def test_unavailable_index_demands_a_scan(self):
        history = plan_cache.explain_filters()
        scan, = [s for s in history.steps if "cache.scan" in s.rules]
        planner = scan.expect.fields["queryPlanner"]
        result = {"namespace": planner.fields["namespace"], "rejectedPlans": [],
                  "indexFilterSet": True, "winningPlan": {"stage": "COLLSCAN"}}
        check(planner, result, {})
        check(planner, {**result, "winningPlan": {"queryPlan": result["winningPlan"]}}, {})
        for bad in ({"indexFilterSet": False}, {"winningPlan": {"stage": "IXSCAN"}}):
            with self.assertRaises(Violation):
                check(planner, {**result, **bad}, {})

    def test_restart_expires_only_process_local_filter_state(self):
        history = plan_cache.lifecycle("unit_restart", reopen=True)
        restart, = [s for s in history.steps if s.reopen_before]
        self.assertEqual(restart.command, "find")
        self.assertTrue(history.steps[-5].expect.fields["filters"].members)
        self.assertEqual(history.steps[-2].command, "listIndexes")
        self.assertEqual(history.steps[-1].expect.fields["filters"].members, [])
