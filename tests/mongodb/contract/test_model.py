"""Conformance-system tests use algebraic examples and synthetic counterexamples only."""

from copy import deepcopy
from dataclasses import replace
from itertools import product
import unittest

import contract
from mongo80.histories import bounded
from mongo80.model import Model
from mongo80.terms import (
    Bag, Bind, Contains, Kind, Long, Number, Ref, Unsupported, Violation, check, resolve,
)


class ContractTests(unittest.TestCase):
    def test_all_rules_have_evidence_and_a_step(self):
        plans = contract.compile_plans()
        self.assertTrue(plans)
        with self.assertRaisesRegex(ValueError, "without histories"):
            contract.validate(plans[:1], contract.rulebook())
        with self.assertRaisesRegex(ValueError, "unbound handles"):
            step = replace(plans[0].steps[0], request={"hello": Ref("future")})
            contract.validate([replace(plans[0], steps=(step,))], contract.rulebook())
        with self.assertRaisesRegex(ValueError, "not locked"):
            contract.check_evidence("manual/reference/fiction.txt#L1", {})
        with self.assertRaisesRegex(ValueError, "missing"):
            contract.check_evidence("manual/x#L9", {"manual/x": ""}, {"manual/x": "one"})

    def test_offline_evidence_bounds_cover_driver_and_manual(self):
        manual = "manual/reference/command/insert.txt"
        driver = "libmongoc/src/libmongoc/src/mongoc/mongoc-collection.c"
        for path, last in ((manual, 376), (driver, 123)):
            bounds = {path: last}
            contract.check_evidence(f"{path}#L1-L{last}", {manual: ""}, limits=bounds)
            with self.assertRaisesRegex(ValueError, "source lines missing"):
                contract.check_evidence(f"{path}#L1-L{last + 1}", {manual: ""}, limits=bounds)
            with self.assertRaisesRegex(ValueError, "bounds missing"):
                contract.check_evidence(f"{path}#L1", {manual: ""}, limits={})

    def test_distinguish_value_types(self):
        for expected, bad in ((Number(1), True), (Number(1, True), 1.0), (True, 1),
                              (Long(0), 0), (2, Long(2)), (Kind.LIVE_CURSOR, Long(0)),
                              (Kind.LIVE_CURSOR, 2), (Kind.POSITIVE, -1), (Kind.NONEMPTY, "")):
            with self.subTest(expected=expected, value=bad), self.assertRaises(Violation):
                check(expected, bad, {})
        check(Number(1), 1.0, {})
        check(Kind.LIVE_CURSOR, Long(-5), {})

    def test_exact_and_open_patterns(self):
        check(Contains({"ok": Number(1)}), {"ok": 1, "extra": 9}, {})
        for doc in ({"ok": 1, "extra": 9}, {}, {"ok": 0}):
            with self.assertRaises(Violation):
                check({"ok": 1}, doc, {})
        with self.assertRaises(Violation):
            check(Contains({"ok": 1}, ("error",)), {"ok": 1, "error": None}, {})
        check(Bag([1, 2, 1]), [2, 1, 1], {})
        for values in ([1, 2], [1, 1, 2, 2], [1, 2, 2]):
            with self.assertRaises(Violation):
                check(Bag([1, 1, 2]), values, {})

    def test_handles_are_scoped_and_atomic(self):
        env = {}
        expected = {"id": Bind("c", Kind.LIVE_CURSOR), "ns": "db.c"}
        with self.assertRaises(Violation):
            check(expected, {"ns": "wrong", "id": Long(8)}, env)
        self.assertEqual(env, {})
        check(expected, {"ns": "db.c", "id": Long(9)}, env)
        check([Ref("c")], [Long(9)], env)
        with self.assertRaises(Violation):
            check(expected, {"ns": "db.c", "id": Long(4)}, env)
        with self.assertRaises(Violation):
            resolve(Ref("c"), {})
        with self.assertRaises(Violation):
            check([Ref("c")], [Long(8)], env)

    def test_duplicate_order_and_failure_counterexamples(self):
        for ordered in (True, False):
            model = Model("duplicates", "items")
            model.issue({"insert": "items", "documents": [{"_id": 1}]})
            model.issue({"insert": "items", "ordered": ordered,
                         "documents": [{"_id": 2}, {"_id": 1}, {"_id": 3}]})
            keys = [1, 2] if ordered else [1, 2, 3]
            self.assertEqual(list(model.state.data), keys)
            expected = model.steps[-1].expect
            error = {"index": 1, "code": 11000, "errmsg": "duplicate"}
            value = {"ok": 1, "n": len(keys) - 1, "writeErrors": [error]}
            check(expected, value, {})
            for patch in ({"ok": 0}, {"n": 3}, {"writeErrors": []},
                          {"writeErrors": [{**error, "index": 0}]},
                          {"writeErrors": [{**error, "code": 70}]}):
                with self.assertRaises(Violation):
                    check(expected, {**value, **patch}, {})

    def test_bounded_state_space(self):
        # A second, integer-only recurrence for the single-key sublanguage.
        words = set()
        for history in bounded():
            word = history.name.split("-")[-1]
            words.add(word)
            n = None
            for i, letter in enumerate(word):
                if letter == "i" and n is None:
                    n = 0
                elif letter == "d":
                    n = None
                elif letter == "e" or (letter == "u" and n is not None):
                    n = (n or 0) + 1
                step = history.steps[2*i+1]
                rows = [] if n is None else [{"_id": 1, "n": n}]
                cursor = {"ns": "contract." + step.request["find"], "id": Long(0),
                          "firstBatch": rows}
                check(step.expect, {"ok": 1, "cursor": cursor}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "cursor": {**cursor, "firstBatch": [{}]}}, {})
        self.assertEqual(words, set(map("".join, product("iude", repeat=3))))

    def test_unknowns_fail_closed_without_side_effects(self):
        m = Model("scope", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1}, {"_id": 2}]})
        state = deepcopy(m.state)
        for request in ({"find": "c", "unsupported": 1},
                        {"find": "c"}, {"find": "c", "sort": {"a": 1}},
                        {"find": "c", "sort": {"_id": 1}, "batchSize": 2},
                        {"update": "c", "updates": [
                            {"q": {"_id": 1}, "u": {"$set": {"f": 9}}},
                            {"q": {}, "u": {"$unknown": {"a": 1}}}]},
                        {"delete": "c", "deletes": [{"q": {}, "limit": 1}]},
                        {"insert": "c", "ordered": False, "documents": [{"_id": 5}, {"_id": 5}]},
                        {"getMore": Ref("missing"), "collection": "c"}):
            with self.subTest(request=request), self.assertRaises(Unsupported):
                m.issue(request)
            self.assertEqual(state, m.state)
            self.assertEqual(len(m.steps), 1)

    def test_cursor_invariant(self):
        m = Model("cursor", "c")
        m.issue({"insert": "c", "documents": [{"_id": i} for i in range(5)]})
        handle = m.issue({"find": "c", "sort": {"_id": -1}, "batchSize": 0})
        with self.assertRaises(Unsupported):
            m.finish()
        delivered = []
        env = {}
        for size, expected in ((2, [4, 3]), (1, [2]), (3, [1, 0])):
            handle = m.issue({"getMore": handle, "collection": "c", "batchSize": size})
            delivered.extend(expected)
            rows = [{"_id": i} for i in expected]
            cursor = {"ns": "contract.c", "nextBatch": rows, "id": Long(8 if handle else 0)}
            step = m.steps[-1]
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "cursor": {**cursor, "nextBatch": []}}, env)
            check(step.expect, {"ok": 1, "cursor": cursor}, env)
            remaining = [row["_id"] for row in m.state.live.get(handle.name, [])] if handle else []
            self.assertEqual(delivered + remaining, [4, 3, 2, 1, 0])
        self.assertIsNone(handle)
        self.assertEqual(m.state.live, {})
        m.finish()

    def test_recovery_requires_a_documented_durability_boundary(self):
        m = Model("recovery", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1}]})
        read = {"find": "c", "filter": {"_id": 1}}
        with self.assertRaisesRegex(Unsupported, "durable boundary"):
            m.issue(read, reopen_before=True)
        m.issue({"insert": "c", "documents": [{"_id": 2}], "writeConcern": {"w": 1, "j": False}})
        self.assertIn("write.ack", m.steps[-1].rules)
        with self.assertRaisesRegex(Unsupported, "durable boundary"):
            m.issue(read, reopen_before=True)
        m.issue({"fsync": 1, "lock": False})
        self.assertEqual(m.steps[-1].request["$db"], "admin")
        m.issue(read, reopen_before=True)
        self.assertIn("storage.recover", m.steps[-1].rules)
        with self.assertRaises(Violation):
            check(m.steps[-1].expect, {"ok": 1, "cursor": {
                "id": Long(0), "ns": "contract.c", "firstBatch": []}}, {})
