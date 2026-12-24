"""BSON comparison brackets, array candidates and whole expression operands."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .bson_cases import tag
from .client import Client
from .path_cases import client_selection, selection
from .terms import (Binary, BsonLimit, Code, DBPointer, Long, Millis, ObjectId, Regex,
                    Symbol, Timestamp, Undefined)

LOW, HIGH = BsonLimit.MIN_KEY, BsonLimit.MAX_KEY
OPS = ("$lt", "$lte", "$gt", "$gte")
OID = ObjectId(bytes(range(12)))


def rows(values):
    return [{"_id": i, "v": value} for i, value in enumerate(values)]


def arrays():
    # Input order from array_comparison_correctness.js. See the interface
    # notes on why its generated resultSet cannot supply the expected IDs.
    return rows([[1, 2], [3, 4], [3, 1], {"test": 5}, [{"test": 7}], [True, False],
                 2, 3, 4, [2], [3], [4], [1, True], [True, 1], [1, 4], [None],
                 LOW, [LOW], [LOW, 3], [3, LOW], HIGH, [HIGH], [HIGH, 3], [3, HIGH],
                 True, False])


def array_bounds():
    return [{"v": {op: value}} for op, values in [
        ("$lt", [2, HIGH, [HIGH], True, [-1], [3], [3, 2], []]),
        ("$gt", [2, LOW, [LOW], True, [2], [15], [3, 3], []]),
        ("$lte", [LOW, [2]]), ("$gte", [HIGH, [3]])] for value in values]


def nested():
    return rows([[], 5, [4], [5], [6], [[4]], [[5]], [[6]], [[], 5], [4, [6]],
                 [[4], [6]], [[[4]]], [[6], [4]], [5, 0], [5, -1], [[5], [5]]])


def nested_bounds():
    both = {"$gt": [5], "$lt": [5]}
    return [{"v": test} for test in [
        *({op: [5]} for op in (*OPS, "$eq")), both, {"$elemMatch": both},
        {"$elemMatch": {"$lt": [5]}}, {"$elemMatch": {"$gt": [5]}},
        {"$not": {"$gt": [5]}}, {"$in": [[5], []]}, {"$nin": [[5], []]},
        {"$all": [[4], [6]]}, {"$all": [[5]]}]]


def documents():
    return rows([{}, {"b": 1}, {"a": 1}, {"a": 2}, {"a": 1, "b": 2}, {"b": 2, "a": 1},
                 {"a": 1.0, "b": 1}, {"z": None}, {"b": "a"}, {"x": [1, 3]},
                 {"a": {"b": LOW}}, {"a": {"b": HIGH}}, [{"a": 1}], [{"a": 1, "b": 2}],
                 [{"b": "a"}, {"z": None}], ["a", {"a": 2}], 1, True, "a", None])


def mixed():
    return rows([1, 2, 3, "ab", "ac", "ad", [1], [1, 2], [1, "ab"], ["ac", 2],
                 {"y": 1}, {"y": "ab"}, {"y": [99, {"z": 1}]}])


def mixed_in():
    a, z = Regex("^a"), Regex("^z")
    trials = [[1, a], [2, a], [[1, 2], a], [a], [{"y": 1}, z], [{"z": 1}, z], [{"y": 99}, z]]
    nested = [[1, 2], [1, a], [{"z": 10}, {"z": 1}, z], [{"z": 10}, {"z": 11}, z]]
    return [{path: {op: args}} for op in ("$in", "$nin")
            for path, choices in (("v", trials), ("v.y", nested)) for args in choices]


def pattern_values():
    return rows(["ab", "ac", "AB", Symbol("ab"), Symbol("AB"), Regex("^ab"),
                 Regex("^ab", "i"), Regex("ab"), [1, Regex("^ab")], ["ax", 1],
                 [Regex("^ab", "i"), "ab"], ["ab", ["ax"]], 1, None])


def patterns():
    a, ab, folded = Regex("^a"), Regex("^ab"), Regex("^ab", "i")
    return [{"v": test} for test in [
        a, ab, folded, {"$regex": "^ab", "$options": "i"}, "ab", {"$lt": "ac"},
        {"$in": [a, 1]}, {"$in": [1, ab, a]}, {"$nin": [1, ab, a]},
        {"$all": [a, 1]}, {"$all": [ab, 1]}, {"$all": [ab, folded]},
        {"$in": [None, a]}, {"$not": ab}]]


def binary_values():
    return rows([Binary(b"\0\0"), Binary(b"\0\0", 1), Binary(b"\x64\0"),
                 Binary(b"\x64\0", 1), Binary(b"\xff"), Binary(b"\0\0\0"),
                 "a", [1, 2], 1, True, False, [False, True], OID, ObjectId(b"\x01" * 12),
                 Millis(-1), Millis(0), Millis(1), Timestamp(2), Timestamp(1), Timestamp(1 << 63),
                 Binary(b"", 2), Binary(b"x", 2), Binary(b"abcd"), Binary(b"xyzab"),
                 Binary(bytes(16), 3), Binary(bytes(16), 4)])


def all_values():
    return rows([["ssl", "security"], [["ssl", "security"], "x"], [["security", "ssl"]],
                 ["security", "ssl"], ["ssl"], [], [2, 2], [[2]], [2], 2,
                 [{"x": 1}, {"x": 2}], [{"x": 2}, {"x": 3}], [{"x": 3}, {"x": 4}]])


def bounds(*values):
    return [{"v": {op: value}} for value in values for op in OPS]


def samples():
    yield "arrays", arrays(), array_bounds(), "compound.arrays", "v"
    yield "nested", nested(), nested_bounds(), "compound.nested", "v"
    selectors = bounds({"a": 1, "b": 2}, {"a": {"c": 1}})
    selectors.extend([{"v": {"$in": [{"b": 2, "a": 1}]}}, {"v": {"$all": [{"a": 1}]}}])
    yield "documents", documents(), selectors, "compound.documents", "v"
    yield "mixed", mixed(), mixed_in(), "compound.mixed", "v"
    yield "patterns", pattern_values(), patterns(), "compound.patterns", None
    selectors = bounds(Binary(b"\0\0", 1), Binary(b"", 2), Binary(bytes(16), 3),
                       OID, True, Millis(0), Timestamp(1))
    selectors.extend({"v": {"$in": choices}} for choices in
                     ([1, Binary(b"\0\0")], [[1, 2], Binary(b"\0\0")], [Regex("^a"), Binary(b"\0\0", 1)]))
    yield "binary", binary_values(), selectors, "compound.binary", "v"
    selectors = [{"v": {"$all": choices}} for choices in
                 ([["ssl", "security"]], ["ssl", "security"], [2, 2], [2], [[2]], [], [{"x": 1}, {"x": 2}])]
    selectors.extend({"v.x": {"$all": pair}} for pair in ([1, 2], [2, 3], [1, 3]))
    yield "all", all_values(), selectors, "compound.all", "v.x"
    limits = rows([LOW, HIGH, None, 4, {"b": "hi"}, Undefined(), "hello"])
    yield "limits", limits, bounds(LOW, HIGH), "compound.limits", "v"
    nulls = rows([None, Undefined(), [None], [Undefined()], [None, Undefined()], [], 1]) + [{"_id": 7}]
    yield "null", nulls, bounds(None), "compound.null", "v"


def pairs():
    # Adjacent ranks, equality within a rank and proper prefixes. Store
    # both directions so an inverted operator cannot satisfy the history.
    order = [LOW, Undefined(), None, -2.5, "a", {}, [], Binary(b"0"), OID, False, Millis(0),
             Timestamp(1), Regex("a"), DBPointer("db.data", OID), Code("a"), Code("a", {}), HIGH]
    ascending = list(zip(order, order[1:])) + [
        ({"z": 1}, {"a": "a"}), ({"a": 1}, {"a": 1, "r": 2}), ({"a": 1}, {"b": 1}),
        ([], [0]), ([0], [0, 0]), ([0, 0], [1]), ([0], [""]), ([5], [[4]]),
        ([{"x": 1}], [{"x": 2}]), (Regex("a"), Regex("a", "i")), (Regex("a"), Regex("aa")),
        (False, True), (Timestamp(3), Timestamp((2**32 - 1) << 32 | 2)),
        (Binary(b"\xff"), Binary(b"\0\0")), (Millis(-1), Millis(0))]
    equal = [(Symbol("a"), "a"), ([1, {"x": 2}], [Long(1), {"x": 2.0}]),
             ({"x": [None]}, {"x": [None]}), ([], []), (Regex("a", "i"), Regex("a", "i"))]
    items = ascending + [(b, a) for a, b in ascending] + equal
    pairs = [{"_id": i, "a": a, "b": b} for i, (a, b) in enumerate(items)]
    return pairs + [{"_id": len(items) + i, **entry} for i, entry in enumerate(
        [{}, {"a": Undefined()}, {"b": Undefined()}, {"a": None}, {"b": None}, {"a": LOW}, {"b": LOW}])]


def comparisons():
    return project(**{op[1:]: {op: ["$a", "$b"]} for op in ("$cmp", "$eq", "$ne", *OPS)})


def histories():
    for case in samples():
        history = selection(*case, family="compound")
        if case[0] == "binary":
            history = tag(history, "wire.binary_layout", ("insert", "find", "aggregate"))
        yield history
    history = run("whole_values", pairs(), [comparisons()])
    insert, result, read = history.steps
    yield replace(history, steps=(insert, replace(result, rules=(*result.rules, "compound.expressions")), read))


def clients():
    for name, data, selectors, _, _ in samples():
        history = client_selection("compound_" + name, data, selectors)
        if name == "binary":
            history = tag(history, "client.binary_layout", ("insert", "find", "aggregate"))
        yield history
    c = Client("whole_values")
    c.insert(pairs(), many=True)
    c.aggregate(comparisons(), batchSize=11)
    c.find({}, sort={"_id": 1}, batchSize=13)
    yield c.finish()
