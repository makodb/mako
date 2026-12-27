"""Command-wide expression evaluation and unsupported element contexts."""

import unittest

from mongo80 import expressions, predicate, selector_cases as cases, writes
from mongo80.terms import Kind, Unsupported, Violation, check


def batch(step, name="firstBatch"):
    return step.expect.fields["cursor"].fields[name]


def ids(step, name="firstBatch"):
    return [r["_id"] for r in batch(step, name)]


class ExpressionSelectors(unittest.TestCase):
    def test_truth_and_null_fallback_are_distinct(self):
        rows = cases.coercions()
        for i, row in enumerate(rows):
            item = row.get("v", expressions.MISSING)
            self.assertIs(expressions.truth(item), i >= 8)
            self.assertIs(expressions.value({"$not": ["$v"]}, row, set()), i < 8)
            result = expressions.value({"$ifNull": ["$v", "absent"]}, row, set())
            self.assertEqual(result, "absent" if i < 3 else item)
        with self.assertRaises(Unsupported):
            expressions.truth(Kind.COUNTER)

    def test_all_four_selectors_agree_on_predicate_membership(self):
        for sample in cases.cases():
            plan = cases.reads(*sample)
            for i in range(1, len(plan.steps) - 2, 4):
                find, aggregate, count, distinct = plan.steps[i:i + 4]
                matched = ids(find)
                self.assertEqual(ids(aggregate), matched)
                self.assertEqual(count.expect.fields["n"].value, len(matched))
                self.assertCountEqual(distinct.expect.fields["values"].members, matched)

    def test_document_operators_and_expression_comparisons(self):
        fields, _, whole = (cases.reads(*case) for case in cases.cases())
        outcomes = [ids(s) for s in fields.steps[1:-1:4]]
        self.assertEqual(outcomes[:7], [[2, 3, 4, 5], [2, 4], [2, 4], [0, 2, 3, 4, 5],
                                        [1], [1, 2, 4], [1, 2, 3]])
        results = [ids(s) for s in whole.steps[1:-1:4]]
        self.assertEqual(results[0], [0, 4, 9])
        self.assertEqual(results[-4:], [[0, 2], [1, 3, 4], [5, 10], [9, 11]])

    def test_binding_survives_a_batch_and_is_local_to_each_command(self):
        first, more, *aggregates = cases.constants().steps[1:-1]
        self.assertEqual(ids(first), [1, 2])
        self.assertEqual(ids(more, "nextBatch"), [4])
        self.assertEqual(first.expect.fields["cursor"].fields["id"].name, more.request["getMore"].name)
        self.assertNotIn("let", more.request)
        self.assertEqual(list(map(ids, aggregates)), [[1, 2, 4], [1, 4], [1]])

    def test_nested_predicates_cannot_acquire_a_top_level_environment(self):
        callback = expressions.selector(set(), "read.expression", {"floor": 1})
        for expression in (cases.GATE, {"x": 3, **cases.GATE}, {"$and": [cases.GATE]}):
            with self.assertRaises(Unsupported):
                predicate.predicate({"v": {"$elemMatch": expression}}, set(), expression=callback)
        query = {"$and": [{"_id": 1}, cases.PAIR]}
        with self.assertRaises(Unsupported):
            writes.choose({}, query, None, False, set(), upsert=True)
        with self.assertRaises(Unsupported):
            predicate.predicate(cases.PAIR, set())

    def test_writes_reevaluate_the_changed_document(self):
        _, update, selected, atomic, deleted, after = cases.mutations().steps
        self.assertEqual(update.expect.fields["nModified"].value, 2)
        self.assertEqual(ids(selected), [3, 4, 5])
        self.assertEqual(atomic.expect.fields["value"]["x"], 13)
        self.assertEqual(deleted.expect.fields["n"].value, 2)
        self.assertEqual([r["x"] for r in batch(after)], [0, 1, 12, 13])
        client = list(cases.clients())[-1]
        self.assertEqual(client.steps[-1].expect.fields["rows"], batch(after))

    def test_ordered_item_failure_keeps_only_the_successful_prefix(self):
        for command in ("update", "delete"):
            _, step, read = cases.ordered(command).steps
            self.assertEqual(len(step.request[step.sequence]), 3)
            reply = {"ok": 1.0, "n": 1, "writeErrors": [{"index": 1, "code": 17276, "errmsg": "unknown"}]}
            if command == "update":
                reply["nModified"] = 1
                self.assertEqual([r["_id"] for r in batch(read) if "changed" in r], [0])
            else:
                self.assertEqual(ids(read), [1, 2, 3, 4, 5])
            check(step.expect, reply, {})
            for field, value in (("index", 0), ("code", 2), ("errmsg", "")):
                wrong = {**reply["writeErrors"][0], field: value}
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, "writeErrors": [wrong]}, {})

    def test_command_and_write_errors_preserve_the_initial_document(self):
        insert, *rejections, read = cases.rejected().steps
        self.assertEqual(len(rejections), 13)
        for step in rejections:
            item = step.command == "update"
            self.assertEqual(step.expect.fields["ok"].value, int(item))
            self.assertEqual("writeErrors" in step.expect.fields, item)
        self.assertEqual(batch(read), insert.request["documents"])
