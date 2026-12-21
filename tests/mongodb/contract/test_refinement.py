from copy import deepcopy
import unittest

import contract
from mongo80 import refinement as keys
from mongo80.terms import Long, Unsupported, Violation, check


class RefinementTests(unittest.TestCase):
    def test_same_fields_with_different_order_cannot_substitute(self):
        p = keys.Refinement("prefix")
        reverse = dict(reversed(list(keys.EXTENDED.items())))
        p.build("reverse", reverse)
        p.refine(reverse)
        self.assertIn("refine.prefix", p.m.steps[-1].rules)
        p.refine(keys.EXTENDED)
        self.assertIn("refine.missing", p.m.steps[-1].rules)
        self.assertEqual(p.key, keys.RANGE)
        p.build("forward", keys.EXTENDED)
        p.refine(keys.EXTENDED)
        self.assertEqual(p.key, keys.EXTENDED)
        p.indexes()
        listed = p.m.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        rows = list(p.catalog.values())
        check(listed, rows[::-1], {})
        wrong = deepcopy(rows)
        wrong[-1]["key"] = reverse
        with self.assertRaises(Violation):
            check(listed, wrong, {})

    def test_sparse_partial_and_unique_requirements(self):
        for options in ({"sparse": True}, {"partialFilterExpression": keys.PARTIAL}):
            p = keys.Refinement("filtered")
            p.build("limited", keys.EXTENDED, **options)
            p.refine(keys.EXTENDED)
            self.assertIn("refine.filtered", p.m.steps[-1].rules)
            p.protect("support")
            self.assertIn("refine.last", p.m.steps[-2].rules)
            self.assertIn("support", p.catalog)
        p = keys.Refinement("rejection")
        p.build("bad", {"v": 1}, unique=True)
        self.assertNotIn("bad", p.catalog)
        with self.assertRaises(Unsupported):
            p.build("bad", keys.EXTENDED, sparse=1)
        with self.assertRaises(Unsupported):
            p.build("bad", {"code": True, "v": 1})
        with self.assertRaises(Unsupported):
            p.build("bad", {"code": "hashed", "v": "hashed"})

    def test_longer_visible_support_becomes_the_last_protected_index(self):
        p = keys.Refinement("last")
        p.build("long", {**keys.EXTENDED, "_id": 1})
        p.refine(keys.EXTENDED)
        p.protect("long", hide=True)
        p.protect("long")
        p.protect("support")
        self.assertEqual(set(p.catalog), {"_id_", "long"})
        self.assertIn("refine.drop", p.m.steps[-2].rules)
        p.indexes()
        rows = list(p.catalog.values())
        with self.assertRaises(Violation):
            check(p.m.steps[-1].expect.fields["cursor"].fields["firstBatch"],
                  [rows[0], {**rows[1], "hidden": True}], {})

    def test_raw_build_response_belongs_to_the_private_shard(self):
        p = keys.Refinement("raw")
        p.build("long", keys.EXTENDED)
        expect = p.m.steps[-1].expect
        env = {"member": "localhost:10001"}
        result = {"ok": 1, "numIndexesBefore": 2, "numIndexesAfter": Long(3)}
        local = "rs/localhost:10001"
        check(expect, {"ok": 1, "raw": {local: result}}, env)
        for wrong in ({}, {"rs/other": result}, {"/localhost:10001": result},
                      {local: {**result, "ok": 0}}, {local: {**result, "numIndexesAfter": 4}},
                      {local: result, "rs/other": result}):
            with self.assertRaises(Violation):
                check(expect, {"ok": 1, "raw": wrong}, env)

    def test_drop_hashed_index_checks_orphans_before_the_drop(self):
        h = keys.drop_hashed()
        commands = [s.command for s in h.steps]
        drop = commands.index("dropIndexes")
        self.assertLess(commands.index("balancerStop"), commands.index("aggregate"))
        self.assertLess(commands.index("aggregate"), drop)
        self.assertLess(drop, commands.index("balancerStart"))
        self.assertEqual(h.steps[drop].request["index"], keys.HASH)
        for s in h.steps[drop + 1:]:
            if s.command == "listIndexes":
                batch = s.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual([m.fields["key"] for m in batch.members], [{"_id": 1}, keys.RANGE])

    def test_monitored_command_preserves_compound_order_without_wrapping_the_request(self):
        h = next(h for h in contract.compile_plans("refinement") if h.name == "driver-place_refine_client")
        checked = []
        for call in h.steps:
            if call.command not in ("refineCollectionShardKey", "createIndexes"):
                continue
            doc = call.request["command"]
            key = doc.get("indexes", [doc])[0]["key"]
            self.assertIs(type(key), dict)
            if len(key) < 2:
                continue
            checked.append(call.command)
            event = call.expect.fields["events"][0]["command"]
            check(event, doc, {})
            wrong = deepcopy(doc)
            wrong.get("indexes", [wrong])[0]["key"] = dict(reversed(list(key.items())))
            with self.assertRaises(Violation):
                check(event, wrong, {})
        self.assertEqual(checked, ["createIndexes", "refineCollectionShardKey"])
