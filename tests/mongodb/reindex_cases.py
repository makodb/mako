"""Standalone reIndex and reads that use each replacement tree."""
from bson import BSON, Binary, Regex

from aggregation_replay import capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import STRICT, envelopes, standalone
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "reindex_checks"
NAME = "reIndex"
SPECS = [
    {"key": {"a": 1}, "name": "a_unique", "unique": True},
    {"key": {"a": -1, "b": 1}, "name": "ab"},
    {"key": {"tags": 1}, "name": "multikey"},
    {"key": {"z": 1}, "name": "partial", "partialFilterExpression": {"a": {"$gte": 4}}},
    {"key": {"flag": 1}, "name": "sparse", "sparse": True},
    {"key": {"a": "hashed"}, "name": "hashed"},
    {"key": {"inactive": 1}, "name": "inactive", "hidden": True},
    {"key": {"time": 1}, "name": "ttl", "expireAfterSeconds": 1000},
    {"key": {"about": "text"}, "name": "words"},
    {"key": {"pos": "2d"}, "name": "planar"},
    {"key": {"geo": "2dsphere"}, "name": "sphere"},
]
ROWS = [{"_id": n, "a": n, "b": n % 4, "tags": [n, n * 2], "z": n, "about": "small dog",
         "pos": [n, n], "geo": {"type": "Point", "coordinates": [n, n]},
         **({"flag": True} if n % 2 else {})} for n in range(10)]
REBUILD = {NAME: "c"}


def create(specs):
    return {"createIndexes": "c", "indexes": specs}


def operations():
    yield from envelopes([NAME], {NAME: ("missing", {})})
    yield "no-database", [{"dropDatabase": 1}], REBUILD
    values = [1, 1.5, True, None, "", ".", "..", "a", ".a", "$cmd", "$bad", "x.$y", "a\0b", {}, [],
              "system.views", "system.profile", "system.buckets.missing", "n" * 270, Binary(bytes(16), 4),
              Regex("abc"), Binary(bytes(4)), Binary(bytes(16), 3)]
    for i, value in enumerate(values):
        for j, extra in enumerate([{}, {"help": True}, {"unknownOption": 1}, {"writeConcern": {}}, STRICT]):
            yield f"namespace-{i}-{j}", [], {NAME: value, **extra}
    yield "empty", [{"create": "c"}], REBUILD
    yield "view", [{"create": "v", "viewOn": "c", "pipeline": []}], {NAME: "v"}
    yield "system-views", [], {NAME: "system.views"}
    yield "loaded", [{"insert": "c", "documents": ROWS}], REBUILD
    for i, spec in enumerate(SPECS):
        yield f"index-{i}", [create([spec])], REBUILD
    for i, extra in enumerate([
        {"maxTimeMS": 0}, {"maxTimeMS": 30000}, {"comment": [1, 2]},
        {"readConcern": {"level": "local"}}, {"apiVersion": "1"},
        {"unknownOption": True}, {"writeConcern": {"w": 1}}, {"writeConcern": {"w": 2}},
        {"force": True}, {"background": 1}, {"indexNames": []}, {"commitQuorum": 1}, STRICT,
    ]):
        yield f"opt-{i}", [], {**REBUILD, **extra}
    yield "duplicate", [], {"insert": "c", "documents": [{"_id": 42, "a": 1}]}
    yield "update", [], {"update": "c", "updates": [{"q": {"a": 1}, "u": {"$set": {"z": 8}}}]}
    yield "erase", [], {"delete": "c", "deletes": [{"q": {"_id": 0}, "limit": 1}]}
    yield "insert", [], {"insert": "c", "documents": [{"_id": 21, "a": 21, "tags": [2, 3]}]}
    yield "renamed", [{"renameCollection": DB + ".c", "to": DB + ".rows", "$db": "admin"}], {NAME: "rows"}
    yield "gone", [], REBUILD
    yield "restored", [{"renameCollection": DB + ".rows", "to": DB + ".c", "$db": "admin"}], REBUILD


def scans():
    for i, hint in enumerate(["_id_", "a_unique", "ab", {"$natural": 1}, None]):
        opts = {"hint": hint} if hint else {}
        for j, batch in enumerate([0, 1, 4]):
            yield f"open-find-{i}-{j}", {"find": "c", "filter": {}, "batchSize": batch, **opts}, [REBUILD]
            yield f"open-aggregate-{i}-{j}", {
                "aggregate": "c", "pipeline": [{"$match": {}}],
                "cursor": {"batchSize": batch}, **opts,
            }, [REBUILD]
    for iteration, changes in enumerate([[], [REBUILD]]):
        for i, (hint, predicate) in enumerate([
            ("_id_", {}), ("_id_", {"_id": {"$gt": 4}}), ("a_unique", {}),
            ("ab", {}), ("multikey", {"tags": 2}), ("partial", {"a": {"$gte": 4}}),
            ("sparse", {"flag": True}), ("hashed", {"a": 2}), ("ttl", {}), ("inactive", {}),
            (None, {"$text": {"$search": "dog"}}),
            (None, {"pos": {"$geoWithin": {"$box": [[2, 2], [7, 7]]}}}),
        ]):
            for j, sort in enumerate([{"_id": 1}, {"_id": -1}]):
                command = {"find": "c", "filter": predicate, "projection": {"_id": 1},
                           "sort": sort, "batchSize": 2}
                if hint is not None:
                    command["hint"] = hint
                yield f"scan-{iteration}-{i}-{j}", command, changes if i == 0 and j == 0 else []


def wire():
    for i, extra in enumerate([
        [(NAME, "other")], [("force", 1), ("force", 2)], [("help", True), ("help", False)],
        [("comment", 1), ("comment", 2)], [("maxTimeMS", 0), ("maxTimeMS", -1)],
        [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
    ]):
        fields = [(NAME, "missing"), *extra, ("$db", DB)]
        for flags in [0, 1]:
            yield f"raw-{i}-{flags}", frame(rawdoc(fields).raw, flags)
    for i, opts in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
        data = BSON.encode({NAME: "missing", **opts, "$db": DB})
        yield f"sequence-{i}", frame(data, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    try:
        records = capture_commands(address, client, DB, operations())
        records += capture_pipeline(address, client, DB, [], scans())
        return records + capture_wire(address, wire())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def reindex_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
