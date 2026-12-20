import unittest

import contract
from mongo80.index_cases import build, collection, records, rows
from mongo80.index_conditions import membership
from mongo80.terms import Long, Millis, Unsupported, Violation, check


class IndexConditionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p for p in contract.compile_plans("index-conditions")}

    def test_selection_controls_existing_and_new_keys(self):
        for i, ids in enumerate(([1, 2, 4], [2, 4], [1, 4])):
            steps = self.cases[f"index_filter_{i}"].steps
            spec, = steps[1].request["indexes"]
            self.assertEqual([r["_id"] for r in rows() if membership(spec)(r)], ids)
            self.assertEqual(steps[1].expect.fields["ok"].value, int(i != 0))
            inserted = steps[4].expect.fields
            self.assertEqual(inserted["n"].value, int(i == 0))
            self.assertEqual("writeErrors" in inserted, i != 0)

    def test_moves_across_partial_filter_release_and_reclaim_a_key(self):
        for name in ("index_partial", "index_partial_restart"):
            steps = self.cases[name].steps
            self.assertEqual(sum(s.reopen_before for s in steps), int(name.endswith("restart")))
            conflicts = [s for s in steps if "catalog.unique" in s.rules]
            self.assertEqual([s.command for s in conflicts], ["insert", "update", "findAndModify"])
            result = steps[-2].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in result], [1, 2, 3, 4, 5])
            self.assertEqual([r.get("score") for r in result], [7, 8, None, 9, 7])
            with self.assertRaises(Violation):
                check(steps[-2].expect, {"ok": 1, "cursor": {"id": Long(0),
                      "ns": steps[-2].expect.fields["cursor"].fields["ns"], "firstBatch": result[1:]}}, {})

    def test_unsupported_partial_filters_are_never_published(self):
        m = collection("domain", rows())
        for expr in ({}, {"score": {"$exists": False}}, {"$nor": [{"score": 1}]},
                     {"score": {"$ne": 6}}, {"$or": [{"a": 1}, {"b": {"$regex": "a"}}]}):
            with self.assertRaises(Unsupported):
                build(m, unique=True, partialFilterExpression=expr)
            self.assertEqual(list(m.state.catalog.indexes), ["_id_"])

    def test_ttl_conversion_preserves_prior_value_on_invalid_interval(self):
        steps = self.cases["index_ttl_convert"].steps
        first, second = (s for s in steps if s.command == "collMod")
        check(first.expect, {"ok": 1, "expireAfterSeconds_new": Long(2**31 - 1)}, {})
        with self.assertRaises(Violation):
            check(first.expect, {"ok": 1, "expireAfterSeconds_old": 0,
                                 "expireAfterSeconds_new": 2**31 - 1}, {})
        self.assertEqual(second.expect.fields["ok"].value, 0)
        listing = steps[-1].expect.fields["cursor"].fields["firstBatch"]
        valid = [{"key": {"_id": 1}, "name": "_id_"}, {"key": {"tag": 1}, "name": "by_tag"}]
        with self.assertRaises(Violation):
            check(listing, valid, {})
        valid[1]["expireAfterSeconds"] = 2**31 - 1
        check(listing, valid, {})

    def test_zero_is_a_real_interval_across_restart(self):
        steps = self.cases["index_ttl_restart"].steps
        first, second = (s for s in steps if s.command == "collMod")
        check(first.expect, {"ok": 1, "expireAfterSeconds_old": 0, "expireAfterSeconds_new": 60}, {})
        with self.assertRaises(Violation):
            check(first.expect, {"ok": 1, "expireAfterSeconds_new": 60}, {})
        self.assertTrue(any(s.reopen_before for s in steps[steps.index(first):steps.index(second)]))
        check(second.expect, {"ok": 1, "expireAfterSeconds_old": 60, "expireAfterSeconds_new": 0}, {})
        self.assertEqual(steps[-2].expect.fields["cursor"].fields["firstBatch"], records() + [{"_id": 5, "tag": 1}])

    def test_eligible_dates_require_a_separate_clock_profile(self):
        m = collection("time", records())
        for seconds in (True, 1.5, "off"):
            with self.assertRaises(Unsupported):
                build(m, expireAfterSeconds=seconds)
        build(m, expireAfterSeconds=0)
        for value in (Millis(0), [Millis(4102444800000), Millis(0)]):
            with self.assertRaises(Unsupported):
                m.issue({"insert": m.collection, "documents": [{"_id": 5, "tag": value}]})
            self.assertNotIn(5, m.state.data)

    def test_partial_hints_need_an_explicit_subset_model(self):
        m = collection("hint", rows())
        build(m, partialFilterExpression={"score": 9})
        with self.assertRaises(Unsupported):
            m.issue({"find": m.collection, "hint": "by_tag"})
