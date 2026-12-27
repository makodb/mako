"""Multikey equality joins derived from the 8.0.38 lookup tests."""

from dataclasses import replace

from .atomic_client import AtomicClient
from .client import ClientHistory
from .decimal128 import parse
from .join_cases import Pair, sorted_rows
from .terms import (Bag, Binary, BsonLimit, Contains, Long, Millis, ObjectId, Regex, Step, Timestamp,
                    Undefined, ok, require)


def docs(name, values):
    return [{"_id": i, name: v} for i, v in enumerate(values)] + [{"_id": len(values)}]


def samples():
    probes = docs("b", [1, None, 0, [1, 2], [[1, 2]], [], [[]], [1, 1, 1], [None, 1]])
    shapes = [None, False, 0, 1, 2, {}, "", [], [1, 2], [2, 1], [1, 1, 2], [None, 1],
              [[1, 2], 3], [[2, 1]], [[[1, 2]]], [[]], [[], 1], [[], None], [[None]]]
    yield "top", "a", docs("a", shapes), probes, "lookup.terminals"
    paths = [1, None, [1], [None], {}, [], [[]], [[{"x": 1}]], {"x": 1}, {"x": [1, 1, 2]},
             {"x": [[1, 2]]}, {"x": None}, {"x": []}, {"x": [[]]}, [{"x": []}, {"x": 1}],
             [{"x": []}, {"y": 1}], [{"x": 1}, {"y": 1}], [{"x": 1}, {"x": None}],
             [{"x": [1, 2]}, {"x": [3, [1]]}], [{"x": [[]]}, {"x": None}], [{"x": 1}, 2]]
    yield "path", "a.x", docs("a", paths), probes, "lookup.branches"
    deep = [1, [1], {"b": 1}, {"b": [1]}, [{"b": {}}], [{"b": {"c": 1}}, {"b": {"c": 1}}],
            {"b": [{"c": [1, 1]}, {}, 2]}, [{"b": {"c": []}}, {"b": {"c": []}}],
            {"b": [{"c": []}, {"c": [[]]}]}, [{"b": [{"c": [1]}, {"c": [2]}]}],
            [{"b": {"c": [[]]}}, {"b": {"c": [[1, 2]]}}, {"b": {}}]]
    yield "deep", "a.b.c", docs("a", deep), probes, "lookup.branches"
    repeats = [{"x": [1, 2, 1]}, {"x": [1, 3, [1, 2]]}, {"x": [1, 3, [2, 1]]},
               {"x": [1, 3, [1]]}, [{"x": 1}, {"x": [1, 2]}], [{"x": 1}, {"x": [[1], 2]}],
               [{"x": [1, 2]}, {"x": [3, [1]]}]]
    yield "repeated", "a.x", docs("a", repeats), docs("b", [1, 1, [1, 1], 3]), "lookup.once"
    types = [0, False, True, Long(0), parse("0.00"), -0.0, 3.14, parse("3.14"), "abc", Regex("abc"),
             Regex("abc", "i"), {"k": 1, "j": 2}, {"j": 2, "k": 1}, Binary(b"abc", 0),
             ObjectId(bytes(range(12))), Millis(123), Timestamp(2 << 32 | 3), BsonLimit.MIN_KEY, BsonLimit.MAX_KEY]
    yield "types", "a", docs("a", types), docs("b", types), "lookup.types"
    nan = float("nan")
    nonfinite = [nan, parse("NaN"), [1, nan], [1, parse("NaN")], None, 1, float("inf")]
    yield "nan", "a", docs("a", nonfinite), docs("b", [nan, parse("NaN"), 1]), "lookup.nan"


def cases():
    for name, path, rows, probes, rule in samples():
        yield name + "_direct", path, "b", rows, probes, rule
        yield name + "_reverse", "b", path, probes, rows, rule
    positions = [[{"x": 1}, {"x": 2}], [{"x": [2, 3, 1]}], [{"x": 1}, {}], [{"x": 2}, {"x": 1}],
                 [{"x": [2, 3]}], {"x": 1}, {"x": [1, 2]}, [{"y": 1}, {"x": 1}]]
    probes = [{"_id": 0, "b": 1}, {"_id": 1, "b": 2}, {"_id": 2, "b": 3}]
    yield "position", "a.0.x", "b", docs("a", positions), [*probes, {"_id": 3, "b": None}], "lookup.position"
    yield "position_reverse", "b", "a.0.x", probes, docs("a", positions), "lookup.position"
    values = [None, [None], Undefined(), [Undefined(), 1], [Undefined(), None], [], 0]
    yield "legacy", "b", "a", docs("b", [None]), docs("a", values), "lookup.undefined"


def stages(source, local, foreign, mode="plain"):
    spec = {"from": source, "localField": local, "foreignField": foreign, "as": "matches"}
    if mode == "ordered":
        spec["pipeline"] = [{"$sort": {"_id": 1}}]
    elif mode == "exclude":
        spec["let"] = {"original": "$_id"}
        spec["pipeline"] = [{"$match": {"$expr": {"$ne": ["$_id", "$$original"]}}},
                            {"$sort": {"_id": -1}}]
    else:
        require(mode == "plain", "join pipeline variant")
    return sorted_rows({"$lookup": spec})


def index(coll, key, direction):
    return {"createIndexes": coll, "indexes": [{"key": {key: direction}, "name": "foreign_key"}]}


def program(name, left, right, rows, foreign, rule, direction):
    p = Pair(f"multi_{name}_{'asc' if direction > 0 else 'desc'}", rows, foreign)

    def run(mode, disk, indexed):
        at = len(p.steps)
        size = len(rows) - 1 if mode == "ordered" and len(rows) > 2 else None
        p.run(stages("stock", left, right, mode), size=size, allowDiskUse=disk)
        current = p.steps[at]
        rules = set(current.rules) | {rule, "lookup.indexed" if indexed else "lookup.scan"}
        p.steps[at] = replace(current, rules=tuple(sorted(rules)))

    run("plain", False, False)
    run("plain", True, False)
    run("ordered", False, False)
    p.other.issue(index("stock", right, direction))
    p.steps.append(p.other.steps[-1])
    run("plain", True, True)
    run("ordered", False, True)
    run("exclude", True, True)
    return p.finish()


def client(name, left, right, rows, foreign, rule):
    local, other = (AtomicClient("keys_" + name + suffix) for suffix in ("_orders", "_stock"))
    local.insert(rows, many=True)
    other.insert(foreign, many=True)
    source = {other.collection: list(other.data.values())}
    calls = [local.calls.pop(), other.calls.pop()]
    local.aggregate(stages(other.collection, left, right), allowDiskUse=False, sources=source)
    other.setup(index(other.collection, right, 1))
    calls.extend([local.calls.pop(), other.calls.pop()])
    local.aggregate(stages(other.collection, left, right), allowDiskUse=True, sources=source)
    opts = {"batchSize": len(rows) - 1} if len(rows) > 2 else {}
    local.aggregate(stages(other.collection, left, right, "ordered"), sources=source, **opts)
    local.aggregate(stages(other.collection, left, right, "exclude"), sources=source)
    local.find({}, sort={"_id": 1})
    other.find({}, sort={"_id": 1})
    return ClientHistory("driver-keys_" + name, tuple([*calls, *local.calls, *other.calls]))

def numeric_null(direction):
    """The release supplies separate index-dependent sets for SERVER-64221."""
    require(direction in (0, 1, -1), "index profile")
    values = {0: {"x": 1}, 1: {"x": [1, 2]}, 2: [{"y": 1}, {"x": 1}],
              3: [{"x": None}, {"x": 1}], 4: [{"x": [1, None]}, {"x": 1}], 5: [1, 2],
              10: [{"x": 1}, {"y": 1}], 11: [{"x": [1, 2]}]}
    records = [{"_id": i, "a": a} for i, a in values.items()]
    local = {"_id": 0, "b": None}
    p = Pair("number_null_" + {0: "plain", 1: "asc", -1: "desc"}[direction], [local], records)
    if direction:
        p.other.issue(index("stock", "a.0.x", direction))
        p.steps.append(p.other.steps[-1])
    # Keep this published example separate from the ordinary matcher.
    ids = {0, 1, 2, 3, 4} if direction else {0, 1, 2, 3, 4, 10, 11}
    result = {**local, "matches": Bag([r for r in records if r["_id"] in ids])}
    cursor = Contains({"id": Long(0), "ns": p.db + ".orders", "firstBatch": [result]})
    rule = "lookup.null_position_index" if direction else "lookup.null_position_scan"
    for disk in (True, False):
        request = {"aggregate": "orders", "pipeline": stages("stock", "b", "a.0.x")[:1],
                   "cursor": {}, "allowDiskUse": disk, "$db": p.db}
        p.steps.append(Step(("wire.body", "wire.frame", rule), request, ok(cursor=cursor)))
    return p.finish()


def histories():
    for case in cases():
        for direction in (1, -1):
            yield program(*case, direction)
    yield from (numeric_null(d) for d in (0, 1, -1))


def clients():
    for case in cases():
        yield client(*case)
