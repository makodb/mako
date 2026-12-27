"""Exercise recursive joins. Sort the output array where the order is unspecified."""
from itertools import product

from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DATABASE = "graph_probe"
BASE = {"from": "edges", "startWith": "$start", "connectFromField": "next",
        "connectToField": "key", "as": "links"}
SORT = {"$set": {"links": {"$sortArray": {"input": "$links", "sortBy": {"_id": 1}}}}}


def graph(**options):
    return {"$graphLookup": {**BASE, **options}}


def cases():
    for index, spec in enumerate([None, 1, [], "a", {}, *[{k: v for k, v in BASE.items() if k != key} for key in BASE],
                                  *[{**BASE, key: 1} for key in ("as", "connectToField", "connectFromField", "depthField", "from")],
                                  *[{**BASE, "maxDepth": v} for v in (-1, 1.5, True, None, "1", -0.1)],
                                  *[{**BASE, "from": v} for v in ("", ".name", "a\x00b", {"db": DATABASE, "coll": "edges"})],
                                  *[{**BASE, "as": v} for v in ("", "$x", "a.", "a..b")],
                                  {**BASE, "connectFromField": "$src"}, {**BASE, "depthField": "$depth"},
                                  {**BASE, "unknown": 1}, {**BASE, "startWith": "$$undefined"},
                                  *[{**BASE, "restrictSearchWithMatch": v} for v in (1, None, "x", {"$bad": 1}, {"$where": "true"})]]):
        yield f"validation-{index}", aggregate([{"$graphLookup": spec}, SORT]), []
    for (index, options), batch in product(enumerate([
        {}, {"depthField": "depth"}, {"depthField": "meta.level", "maxDepth": 0},
        {"maxDepth": 1, "depthField": "depth"}, {"maxDepth": 2.0}, {"maxDepth": 20},
        {"restrictSearchWithMatch": {"open": True}, "depthField": "depth"},
        {"restrictSearchWithMatch": {"key": {"$ne": "B"}}},
        {"restrictSearchWithMatch": {"key": "$start"}},
        {"from": "absent"}, {"from": "active", "depthField": "d"},
        {"connectToField": "_id", "startWith": [1, 3, 4]},
        {"startWith": {"$ifNull": ["$start", "B"]}}, {"startWith": []},
        {"startWith": ["A", "C", "A"], "depthField": "distance"},
        {"connectToField": "nested.key", "connectFromField": "nested.next", "depthField": "d"},
        {"startWith": "$missing"}, {"startWith": None},
        {"startWith": "A", "depthField": "next", "maxDepth": 3},
    ]), (0, 1, 101)):
        yield f"traverse-{index}-{batch}", aggregate([graph(**options), SORT], batch), []
    for index, options in enumerate([
        {"maxDepth": n} for n in (0, Int64(1), 2.0, Decimal128("1"), Decimal128("2.5"),
                                   -1.5, float("nan"), float("inf"), 1e40)
    ] + [
        {"from": {"db": "local", "coll": "oplog.rs"}}, {"from": {"x": 1}}, {"from": "a$b"},
        {"connectFromField": ""}, {"connectToField": ""}, {"depthField": ""},
        {"startWith": {"$literal": {"$test": 1}}},
        {"startWith": [None, "B"]}, {"startWith": [1.0, Decimal128("2")], "connectToField": "_id"},
        {"startWith": [["B", "Q"]]}, {"depthField": "_id"}, {"depthField": "nested.key"},
        {"startWith": "Q", "maxDepth": 1}, {"startWith": "$ROOT"},
        {"restrictSearchWithMatch": {"$or": [{"key": "A"}, {"key": "B"}]}},
        {"restrictSearchWithMatch": {"$expr": {"$eq": ["$open", True]}}},
        {"restrictSearchWithMatch": {"$text": {"$search": "words"}}},
    ]):
        sort = {"$set": {"links": {"$sortArray": {"input": "$links", "sortBy": {"_id": 1, "key": 1}}}}}
        yield f"option-{index}", aggregate([graph(**options), sort], 1), []
    yield "strict", aggregate([graph(), SORT], 1, apiVersion="1", apiStrict=True), []
    yield "let", aggregate([graph(startWith="$$seed"), SORT], 1, let={"seed": "C"}), []
    yield "restrict-let", aggregate([graph(restrictSearchWithMatch={"$expr": {"$ne": ["$key", "$$skip"]}}), SORT],
                                    1, let={"skip": "B"}), []
    yield "dotted", aggregate([graph(**{"as": "out.links", "startWith": "C", "maxDepth": 0})]), []
    yield "unwind", aggregate([graph(depthField="d"), {"$unwind": "$links"},
                               {"$sort": {"_id": 1, "links._id": 1}}], 1), []
    yield "facet", aggregate([{"$facet": {"a": [graph(), SORT], "b": [{"$count": "total"}]}}]), []
    yield "documents", aggregate([{"$documents": [{"start": "C"}]}, graph(), SORT], 1, 1), []
    yield "lookup", aggregate([{"$lookup": {"from": "left", "let": {"seed": "$start"}, "as": "out",
                                           "pipeline": [{"$limit": 1}, graph(startWith="$$seed"), SORT]}}], 1), []
    yield "count", aggregate([graph(), {"$project": {"n": {"$size": "$links"}}}]), []
    yield "no-id", aggregate([graph(**{"from": "without_id"}), SORT]), []
    yield "divide", aggregate([graph(startWith={"$divide": [1, 0]}), SORT], 0), []
    yield "later-create", aggregate([graph(**{"from": "later"}), SORT], 0), [
        {"insert": "later", "documents": [{"_id": 1, "key": "A"}]}]
    for index, (seed, later) in enumerate([
        ("A", "A"), ("B", "A"), ("A", "B"), ("B", "Q"), ("Q", "B"), ("missing", "missing"),
        (["A", "B"], "A"), (["A", "B"], "B"), ("B", ["A", "B"]), (None, None),
    ]):
        # The second page combines previously seen and new keys after replacement.
        yield f"cache-{index}", aggregate([
            {"$documents": [{"start": value} for value in (seed, "unrelated", later, later)]},
            graph(**{"from": f"cache{index}", "maxDepth": 0, "depthField": "distance"}), SORT,
        ], 1, 1), [
            {"drop": f"cache{index}"},
            {"insert": f"cache{index}", "documents": [{"_id": 40, "key": ["A", "B", "Q", "missing", None]}]},
        ]
    yield "later-drop", aggregate([graph(), SORT], 1), [{"drop": "edges"}]


def capture(address, client):
    setup = [
        {"dropDatabase": 1},
        {"insert": "left", "documents": [{"_id": 1, "start": "A"}, {"_id": 2, "start": ["B", "C"]},
                                         {"_id": 3, "start": "X"}, {"_id": 4, "start": None}, {"_id": 5}]},
        {"insert": "edges", "documents": [
            {"_id": 1, "key": "A", "next": ["B", "C"], "open": True, "nested": {"key": "A", "next": "B"}},
            {"_id": 2, "key": "B", "next": "D", "open": False, "nested": [{"key": "B", "next": ["C"]}]},
            {"_id": 3, "key": "C", "next": ["D", "C"], "open": True, "nested": {"key": "C"}},
            {"_id": 4, "key": "D", "next": "A", "open": True},
            {"_id": 5, "key": ["B", "Q"], "next": "E", "open": True},
            {"_id": 6, "key": "E", "open": True}, {"_id": 7, "key": None}, {"_id": 8}]},
        {"create": "active", "viewOn": "edges", "pipeline": [{"$match": {"open": True}}]},
        {"create": "without_id", "viewOn": "edges", "pipeline": [{"$unset": "_id"}]},
    ]
    for index in range(10):
        setup.append({"insert": f"cache{index}", "documents": [
            {"_id": 1, "key": "A"}, {"_id": 2, "key": "B"}, {"_id": 3, "key": ["B", "Q"]},
            {"_id": 4, "key": None}]})
    return capture_pipeline(address, client, DATABASE, setup, cases())


def graph_lookup(addresses, client):
    return compare_pipeline(addresses, client, capture)
