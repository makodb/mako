"""Multi-source recursive joins with cycles, pruning, depth and pagination."""

from .client import Client, ClientHistory
from .join_cases import Pair, sorted_rows
from .model import Model


def starts():
    keys = ["a", "z", ["b", "c"], ["c", "b", "c"], "d"]
    return [{"_id": i, "at": k, "name": "b"} for i, k in enumerate(keys, 1)]


def nodes():
    return [{"_id": 11, "node": "a", "to": ["b", "c"], "name": "$name", "open": True},
            {"_id": 12, "node": "b", "to": ["a", "d"], "name": "b", "open": False},
            {"_id": 13, "node": "c", "to": ["a"], "name": "c", "open": True},
            {"_id": 14, "node": "d", "to": "e", "name": "d", "open": True},
            {"_id": 15, "node": "e", "to": ["f"], "name": "e", "open": True},
            {"_id": 16, "node": "f", "name": "f", "open": True}]


def travel(source="stock", **options):
    return sorted_rows({"$graphLookup": {"from": source, "startWith": "$at", "connectFromField": "to",
                                          "connectToField": "node", "as": "hits", **options}})


def histories():
    p = Pair("graph", starts(), nodes())
    p.run(travel())
    for limit in (0, 1, 2, 3):
        p.run(travel(depthField="level", maxDepth=limit), size=2)
    p.run(travel(depthField="level"))
    yield p.finish()

    p = Pair("graph_gate", starts(), nodes())
    for query in ({"open": True}, {"name": "$name"}, {"_id": {"$lt": 14}}):
        p.run(travel(restrictSearchWithMatch=query, depthField="step"))
    p.run(travel(startWith={"$literal": ["b", "f"]}, maxDepth=1))
    yield p.finish()

    p = Pair("graph_errors", starts(), nodes())
    for bad in (-1, 0.5):
        p.run(travel(maxDepth=bad))
    yield p.finish()

    m = Model("graph_self", "parents")
    rows = [{"_id": 1, "to": 0}, {"_id": 2, "to": 1}, {"_id": 3, "to": 2}, {"_id": 4, "to": 2}]
    m.issue({"insert": m.collection, "documents": rows})
    stages = travel(m.collection, startWith="$to", connectToField="_id", depthField="level")
    m.issue({"aggregate": m.collection, "cursor": {}, "pipeline": stages}, sources={m.collection: rows})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    yield m.finish()


def clients():
    local, other = Client("graph_starts"), Client("graph_nodes")
    local.insert(starts(), many=True)
    other.insert(nodes(), many=True)
    sources = {other.collection: list(other.data.values())}
    for extra in ({"maxDepth": 2}, {"restrictSearchWithMatch": {"open": True}}):
        local.aggregate(travel(other.collection, depthField="distance", **extra), batchSize=2, sources=sources)
    other.find({}, sort={"_id": 1})
    local.find({}, sort={"_id": 1})
    yield ClientHistory("driver-graph", (local.calls[0], other.calls[0], *local.calls[1:], other.calls[-1]))
