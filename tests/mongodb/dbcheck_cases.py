"""Parse dbCheck command, invocation, database, wire and option envelopes."""
from itertools import product

from bson import Binary, BSON, Decimal128, Int64

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "dbcheck_missing"
MODES = ["dataConsistency", "dataConsistencyAndMissingIndexKeysCheck", "extraIndexKeysCheck"]


def commands():
    for kind, target in [("single", "rows"), ("database", 1)]:
        for i, opts in enumerate([
                {}, {"help": True}, {"help": 1}, {"help": False}, {"help": "x"}, {"unknown": 1, "help": True},
                {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "2"}, {"writeConcern": {"w": 1}},
                {"writeConcern": 7}, {"readConcern": {"level": "local"}}, {"readConcern": {"level": "majority"}},
                {"maxTimeMS": -1}, {"maxTimeMS": "x"}, {"comment": {}}, {"$readPreference": {"mode": "secondary"}},
                {"unknown": True, "writeConcern": {"w": 1}}, {"unknown": True, "maxTimeMS": -1},
                {"unknown": True, "help": False}, {"maxCount": 1, "unknown": False}, {"$db": "local"},
                {"$db": "local", "snapshotRead": False}, {"help": True, "maxDocsPerBatch": -1}]):
            yield f"{kind}-options-{i}", [], {"dbCheck": target, **opts}
        for field in ["maxDocsPerBatch", "maxBatchTimeMillis", "snapshotRead", "batchWriteConcern", "maxCount",
                      "maxSize", "minKey", "maxKey", "start", "end", "validateMode", "secondaryIndex",
                      "skipLookupForExtraKeys", "bsonValidateMode", "unknown"]:
            for i, value in enumerate([None, True, False, "x", {}, [], 0, -1, 1, 9, 10, 10_000, 10_001, 20_000,
                                       20_001, Decimal128("-3.75"), -1.75, float("inf"), Int64(2**63-1)]):
                yield f"{kind}-{field}-{i}", [], {"dbCheck": target, field: value}
        for i, concern in enumerate([{"j": True, "w": 0}, {"w": "x"}, {"w": 60}, {"w": 1, "wtimeout": -1},
                                     {"w": 2}, {"w": "majority"}, {"x": 1}, {"w": -1}, {"w": 0}]):
            yield f"{kind}-concern-{i}", [], {"dbCheck": target, "batchWriteConcern": concern}
    targets = [True, False, None, "", ".bad", "a..b", "x\0y", "system.views", {}, [], 0, -1, 0.5, 2, Decimal128("1"),
               Binary(b"x"*16, 4), "a$b", "$test", "x" * 251, "$cmd", "system.buckets.x"]
    for i, (target, ask_help) in enumerate(product(targets, [False, True])):
        yield f"target-{i}", [], {"dbCheck": target, "help": ask_help}
    for i, (mode, index, skip) in enumerate(product(MODES + [None], [None, "", "x_1"], [False, True])):
        yield f"modes-{i}", [], {"dbCheck": "rows", "validateMode": mode, "secondaryIndex": index,
                                 "skipLookupForExtraKeys": skip}
    for mode in ["kFull", "kDefault", "kExtended", "full", "extended", "default"]:
        yield f"bson-{mode}", [], {"dbCheck": "rows", "bsonValidateMode": mode}
    yield "view", [{"create": "view", "viewOn": "rows", "pipeline": []}], {"dbCheck": "view"}


def wire_cases():
    for tag, target in [("single", "rows"), ("database", 1)]:
        for i, opts in enumerate([{}, {"help": True}, {"readConcern": 4}, {"unknown": True}]):
            body = BSON.encode({"dbCheck": target, **opts, "$db": DB})
            yield f"{tag}-sequence-{i}", frame(body, sequence=("foo", [{}]))
        for key in ["dbCheck", "maxDocsPerBatch", "batchWriteConcern", "unknown", "start",
                    "snapshotRead", "help", "comment", "validateMode", "$db"]:
            a = {"dbCheck": target, "batchWriteConcern": {}, "start": {}, "validateMode": "dataConsistency",
                 "$db": DB}.get(key, 1)
            for i, b in enumerate([a, None, "wrong", 0]):
                pairs = [("dbCheck", target)]
                if key != "dbCheck":
                    pairs.append((key, a))
                pairs.append((key, b))
                if key != "$db":
                    pairs.append(("$db", DB))
                yield f"{tag}-dup-{key}-{i}", frame(rawdoc(pairs).raw)


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_wire(address, wire_cases())
            records.extend(capture_commands(address, client, DB, commands()))
            return records
        finally:
            conn.drop_database(DB)


def dbcheck_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
