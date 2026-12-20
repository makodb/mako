import unittest

import contract
from mongo80.crud_cases import start
from mongo80.terms import Unsupported, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class CrudOptionsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p.steps for p in contract.compile_plans("crud-options")}

    def test_only_attempted_statements_have_effects_or_errors(self):
        for name in ("update", "delete"):
            for mode, changed, failures in (("default", {1}, [1]), ("ordered", {1}, [1]),
                                            ("unordered", {1, 3, 5}, [1, 3]), ("first", set(), [0]),
                                            ("success", {1, 2, 3}, [])):
                with self.subTest(name=name, mode=mode):
                    *_, write, read = self.cases["options_" + name + "_" + mode]
                    reply = {"ok": 1, "n": len(changed)}
                    if name == "update":
                        reply["nModified"] = len(changed)
                    if failures:
                        reply["writeErrors"] = [{"index": i, "code": 1, "errmsg": "error"}
                                                for i in reversed(failures)]
                    check(write.expect, reply, {})
                    with self.assertRaises(Violation):
                        check(write.expect, {**reply, "n": len(changed) + 1}, {})
                    if failures:
                        reply["writeErrors"][0]["index"] = 43
                        with self.assertRaises(Violation):
                            check(write.expect, reply, {})
                    self.assertEqual(rows(read), [
                        {"_id": i, "k": i, "v": 10 * i if i in changed else i % 2}
                        for i in range(1, 6) if name != "delete" or i not in changed])

    def test_missing_statements_and_extra_errors_are_rejected(self):
        for name in ("update", "delete"):
            write = self.cases["options_" + name + "_unordered"][-2]
            fields = {"ok": 1, "n": 3, "nModified": 3}
            for ids in ([], [1], [1, 1], [1, 3, 4]):
                fields["writeErrors"] = [{"index": i, "code": 1, "errmsg": "error"} for i in ids]
                with self.assertRaises(Violation):
                    check(write.expect, fields, {})

    def test_let_scope_and_temporal_order(self):
        *_, atomic, single, many, read = self.cases["options_variables"]
        self.assertEqual(atomic.expect.fields["value"]["v"], 4)
        self.assertEqual(single.expect.fields["n"].value, 1)
        self.assertEqual(many.expect.fields["n"].value, 2)
        self.assertEqual([r["_id"] for r in rows(read)], [1, 5])
        for step in (atomic, single, many):
            self.assertIn("crud.unbounded", step.rules)
        for step in (single, many):
            self.assertIn("expr.variables", step.rules)
            self.assertEqual(step.request["maxTimeMS"], 0)

    def test_read_hints_keep_counts_and_values(self):
        for step in self.cases["options_reads"][2:-1]:
            self.assertIn("crud.read_hint", step.rules)
            if step.command == "count":
                check(step.expect, {"ok": 1, "n": 2}, {})
            else:
                check(step.expect, {"ok": 1, "values": [1, 0]}, {})

    def test_unsupported_options_and_overlapping_selections_leave_no_state(self):
        m = start("outside")
        old = m.state
        d = {"q": {"k": 1}, "limit": 1}
        for request in ({"delete": m.collection, "deletes": [d, d], "ordered": False},
                        {"delete": m.collection, "deletes": [d], "ordered": 1},
                        {"delete": m.collection, "deletes": [{**d, "hint": {"k": True}}]},
                        {"count": m.collection, "query": {"k": 1}, "hint": "absent_index"},
                        {"distinct": m.collection, "key": "k", "maxTimeMS": True},
                        {"findAndModify": m.collection, "query": {"k": 1}, "remove": True, "maxTimeMS": 5},
                        {"update": m.collection, "ordered": False,
                         "updates": [{"q": d["q"], "u": {"$set": {"k": 4}}}]}):
            with self.assertRaises(Unsupported):
                m.issue(request)
            self.assertIs(m.state, old)
            self.assertEqual(len(m.steps), 2)
