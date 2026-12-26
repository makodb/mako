"""Reject incorrect build, partial write and post-image predictions."""

import unittest

import contract
from mongo80 import compound_unique as cu
from mongo80.terms import Long, Violation, check, same_pattern


def cursor(step, rows):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": "contract." + step.request[step.command],
                                "firstBatch": rows}}


class CompoundUnique(unittest.TestCase):
    def setUp(self):
        self.write, self.build = (p.steps for p in cu.histories(driver=False))

    def test_insert_prefix_and_update_failure(self):
        for i, index, counts in ((4, 1, {"n": 1}), (8, 0, {"n": 0, "nModified": 0})):
            error = {"index": index, "code": 11000, "errmsg": "duplicate pair"}
            reply = {"ok": 1, **counts, "writeErrors": [error]}
            expected = self.write[i].expect
            check(expected, reply, {})
            for change in ({"n": 2}, {"writeErrors": []}, {"writeErrors": [{**error, "index": 3}]},
                           {"writeErrors": [{**error, "code": 121}]}):
                with self.assertRaises(Violation):
                    check(expected, {**reply, **change}, {})
        prefix = [cu.document(1, "a", 1), cu.document(2, "b", 1), cu.document(3, "a", 2)]
        post = self.write[5]
        check(post.expect, cursor(post, prefix), {})
        for wrong in (prefix[:2], prefix + [cu.document(5, "a", 3)]):
            with self.assertRaises(Violation):
                check(post.expect, cursor(post, wrong), {})

    def test_failed_array_update_preserves_every_value(self):
        post = self.write[9]
        rows = [cu.document(1, "a", 1), cu.document(2, "b", 1), cu.document(3, "a", 2),
                cu.document(5, "a", [3, 3, 4]), cu.document(6, "b", [3, 4])]
        check(post.expect, cursor(post, rows), {})
        for i, value in ((2, [5]), (2, [5, 4]), (3, [3, 4])):
            changed = rows.copy()
            changed[i] = {**rows[i], "slot": value}
            with self.assertRaises(Violation):
                check(post.expect, cursor(post, changed), {})

    def test_catalog_after_rejection_and_repair(self):
        primary = {"name": "_id_", "key": {"_id": 1}}
        pair = {"name": "tenant_slot", "key": {"tenant": 1, "slot": 1}, "unique": True}
        rejected, repaired = self.build[2], self.build[7]
        check(rejected.expect, cursor(rejected, [primary]), {})
        with self.assertRaises(Violation):
            check(rejected.expect, cursor(rejected, [primary, pair]), {})
        check(repaired.expect, cursor(repaired, [pair, primary]), {})
        for bad in ({"key": {"slot": 1, "tenant": 1}}, {"unique": False}):
            with self.assertRaises(Violation):
                check(repaired.expect, cursor(repaired, [primary, {**pair, **bad}]), {})

    def test_both_transports(self):
        registry = contract.rulebook()
        for driver in (False, True):
            plans = list(cu.histories(driver=driver))
            used = {k for p in plans for step in p.steps for k in step.rules}
            contract.validate(plans, {k: registry[k] for k in used}, "client" if driver else "wire")
        for steps, c in zip((self.write, self.build), plans, strict=True):
            for raw, call in zip(steps, c.steps, strict=True):
                reply = call.expect.fields["reply"]
                if raw.command in ("listIndexes", "find"):
                    for expected, request in ((raw.expect, raw.request), (reply, call.request["command"])):
                        self.assertEqual(expected.fields["cursor"].fields["ns"], "contract." + request[raw.command])
                    self.assertTrue(same_pattern(raw.expect.fields["cursor"].fields["firstBatch"],
                                                 reply.fields["cursor"].fields["firstBatch"]))
                else:
                    self.assertTrue(same_pattern(raw.expect, reply))
        self.assertIs(plans[0].steps[4].expect.fields["success"], True)
        self.assertIs(plans[1].steps[1].expect.fields["success"], False)
