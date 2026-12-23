"""A closed set of bounded, in-memory BSON feeds for compute-mode aggregation."""

from dataclasses import dataclass

from . import placement
from .terms import Bind, History, Kind, Long, Ref, Step, fail, ok

PROFILE = "compute"
SUITE = "external-pipes"
OPTION = "$_externalDataSources"
DB = "compute"
COLL = "input"
NS = DB + "." + COLL
FIRST, SECOND = "left.bson", "right.bson"
LEFT = ({"_id": 1, "g": "a", "v": 3}, {"_id": 2, "g": "a", "v": 4},
        {"_id": 3, "g": "b", "v": 8})
RIGHT = ({"_id": 4, "g": "a", "v": 6}, {"_id": 5, "g": "b", "v": 7})
ROWS = [*LEFT, *RIGHT]


@dataclass(frozen=True)
class Input(Step):
    feeds: tuple = ()


def info(name):
    return {"url": "file://" + name, "storageType": "pipe", "fileType": "bson"}


def source(coll, *names):
    return {"collName": coll, "dataSources": [info(n) for n in names]}


def request(declarations, pipeline, collection=COLL):
    return {"aggregate": collection, "pipeline": pipeline, "cursor": {}, OPTION: declarations, "$db": DB}


def stream(label, pipeline, rows):
    parts = [source(COLL, FIRST), source("more", SECOND)] if label == "union" else [source(COLL, FIRST, SECOND)]
    cmd = request(parts, pipeline)
    step = Input(("wire.frame", "wire.body", "pipes." + label), cmd,
                 placement.cursor(rows, NS), feeds=((FIRST, LEFT), (SECOND, RIGHT)))
    return History("pipes_" + label, (step,), PROFILE)


def paged():
    cmd = request([source(COLL, FIRST)], [])
    cmd["cursor"] = {"batchSize": 2}
    rules = ("wire.frame", "wire.body", "pipes.page")
    token = Ref("external", Kind.LIVE_CURSOR)
    opened = ok(cursor={"ns": NS, "id": Bind(token.name, token.kind), "firstBatch": list(LEFT[:2])})
    first = Input(rules, cmd, opened, feeds=((FIRST, LEFT),))
    get = {"getMore": token, "collection": COLL, "$db": DB}
    last = Step(rules, get, ok(cursor={"ns": NS, "id": Long(0), "nextBatch": [LEFT[-1]]}))
    return History("pipes_page", (first, last), PROFILE)


def invalid():
    match = [{"$match": {"g": "a"}}]
    yield "none", request([], match), 7039002
    yield "empty", request([source(COLL)], match), 7039001
    for key in ("fileType", "storageType", "url"):
        entry = source(COLL, FIRST)
        del entry["dataSources"][0][key]
        yield "missing_" + key, request([entry], match), 40414
    for key in "storageType", "fileType":
        entry = source(COLL, FIRST)
        entry["dataSources"][0][key] = "unknown"
        yield "unknown_" + key, request([entry], match), 2
    yield "namespace", request([source(COLL, FIRST)], match, "unbound"), 7039003
    for stage in "$out", "$merge":
        yield stage[1:], request([source(COLL, FIRST), source("output", SECOND)], [{stage: "output"}]), 7239302
    yield "collectionless", request([], [{"$documents": [{"g": "a"}]}], 1), 7604400


def histories():
    for name, body, code in invalid():
        step = Step(("wire.frame", "wire.body", "pipes.invalid"), body, fail(code))
        yield History("pipes_invalid_" + name, (step,), PROFILE)
    yield stream("order", [], ROWS)
    yield stream("count", [{"$count": "objects"}], [{"objects": len(ROWS)}])
    yield stream("match", [{"$match": {"g": "a"}}], [row for row in ROWS if row["g"] == "a"])
    group = {"$group": {"_id": "$g", "n": {"$count": {}}, "total": {"$sum": "$v"}}}
    yield stream("group", [group, {"$sort": {"_id": 1}}],
                 [{"_id": "a", "n": 3, "total": 13}, {"_id": "b", "n": 2, "total": 15}])
    yield stream("union", [{"$unionWith": "more"}, {"$sort": {"_id": 1}}], ROWS)
    yield paged()
