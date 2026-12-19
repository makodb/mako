"""Database profiler admission, saved filters and projected operation history."""
from bson import BSON, Decimal128, Int64, Regex
from pymongo.errors import OperationFailure
from aggregation_replay import aggregate, capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB, OTHER = "profiler_tests", "other_profiler_tests"
HISTORY = "system.profile"
RESET = {"profile": 0, "filter": "unset", "slowms": 100, "sampleRate": 1}
STATUS = {"profile": -1}


def commands():
    yield from envelopes(["profile"], {"profile": (-1, {})})
    numbers = [None, False, True, [], {}, "1", -2, -1, -0.3, 0, 0.5, 1, 1.9, 2, 3, 99,
               Int64(2**31), Int64(2**33 + 1), Decimal128("0.2"), Decimal128("1.8"),
               Decimal128("0"), Decimal128("-1"), Decimal128("NaN"), float("nan")]
    for key in ["profile", "slowms", "sampleRate", "filter"]:
        for i, value in enumerate(numbers):
            for j, opts in enumerate([{}, {"help": True}, {"unknown": 1}, {"maxTimeMS": -1},
                                      {"writeConcern": {"w": 1}}, STRICT]):
                yield f"type-{key}-{i}-{j}", [RESET], {**STATUS, key: value, **opts}
            yield f"result-{key}-{i}", [], STATUS
    filters = [
        "unset", {}, {"op": "query"}, {"ns": DB + ".c", "op": "command"},
        {"millis": {"$gte": 2, "$lte": 6}, "appName": {"$ne": "test"}},
        {"command.comment": {"$exists": False}}, {"ns": Regex("^test", "i")},
        {"op": {"$in": ["query", "insert", "query"]}}, {"op": {"$in": []}},
        {"op": {"$nin": ["query", "insert"]}}, {"op": {"$type": "string"}},
        {"$or": [{"op": "query"}, {"op": "insert"}]}, {"$nor": [{"op": "query"}]},
        {"$and": [{"appName": "test"}]}, {"$comment": "constant"},
        {"$expr": {"$gt": ["$millis", 2]}}, {"$expr": {"$eq": ["$bad", "1"]}},
        {"x.y": "bad"}, {"$bad": 1}, {"op": {"$bad": 1}}, {"$text": {"$search": "x"}},
        {"$where": "true"}, {"$or": []}, {"$or": [{"readConcern": {}}]},
    ]
    for i, value in enumerate(filters):
        for j, opts in enumerate([{}, {"sampleRate": -0.1}, {"unknown": 1}, {"help": True},
                                  {"slowms": 42, "sampleRate": 0.25}, {"readConcern": {"level": "majority"}}]):
            yield f"filter-{i}-{j}", [RESET], {**STATUS, "filter": value, **opts}
            yield f"filter-status-{i}-{j}", [], STATUS
    for key in ("op ns command originatingCommand docsExamined keysExamined nreturned nMatched nModified "
                "nUpserted ninserted ndeleted keysInserted keysDeleted execStats allUsers user appName ts "
                "millis cpuNanos flowControl responseLength protocol storage locks numYield client planSummary "
                "cursorid cursorExhausted errCode errMsg errName exception exceptionCode replanned replanReason "
                "fromMultiPlanner fromPlanCache queryHash planCacheKey planCacheShapeHash hasSortStage usedDisk "
                "writeConflicts numYields remoteOpWaitMillis writeConcern readConcern comment workingMillis "
                "durationMillis ok query queryFramework reslen transaction db microsecs clientMetadata "
                "prepareReadConflicts commandName nBatches queryShapeHash planningTimeMicros").split():
        yield f"field-{key}", [RESET], {**STATUS, "filter": {key: {"$exists": True}}}
    yield "both", [RESET], {"profile": 1, "slowms": -1, "sampleRate": 0.5, "filter": {"op": "query"}}
    yield "local", [], STATUS
    yield "other", [], {**STATUS, "$db": OTHER}
    yield "keep", [], {"profile": 2}
    yield "retained", [], STATUS
    yield "active-drop", [], {"drop": HISTORY}
    yield "clear", [], {"profile": 0, "filter": "unset"}
    yield "inactive-drop", [], {"drop": HISTORY}
    yield "regular", [{"create": HISTORY}], {"profile": 2, "slowms": 17, "sampleRate": 0.01}
    yield "unchanged", [], STATUS
    yield "regular-drop", [], {"drop": HISTORY}
    yield "reuse", [{"create": HISTORY, "capped": True, "size": 4096}], {"profile": 1, "filter": {"op": "command"}}
    yield "db-drop", [], {"dropDatabase": 1}
    yield "after-drop", [], STATUS
    for cmd in [{"insert": HISTORY, "documents": [{"_id": 1}]},
                {"createIndexes": HISTORY, "indexes": [{"key": {"x": 1}, "name": "x_1"}]},
                {"update": HISTORY, "updates": [{"q": {}, "u": {"$set": {"x": 2}}}]},
                {"delete": HISTORY, "deletes": [{"q": {}, "limit": 0}]},
                {"findAndModify": HISTORY, "query": {}, "remove": True}]:
        yield "reserved-" + next(iter(cmd)), [RESET], cmd
    yield "restore", [RESET, {"dropDatabase": 1}], STATUS


def activity(address, client):
    actions = [
        {"insert": "c", "documents": [{"_id": 1, "n": 10}, {"_id": 2, "n": 20}], "comment": "seed"},
        {"find": "c", "filter": {"n": 10}, "comment": "read"},
        {"find": "c", "filter": {"n": 30}},
        {"count": "c"}, {"distinct": "c", "key": "n"}, aggregate([], source="c"),
        {"update": "c", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 1}}},
                                      {"q": {"_id": 2}, "u": {"$inc": {"n": 0}}},
                                      {"q": {"_id": 3}, "u": {"$set": {"n": 30}}, "upsert": True}]},
        {"delete": "c", "deletes": [{"q": {"n": 20}, "limit": 1}, {"q": {}, "limit": 0}]},
    ]
    shape = {key: 1 for key in ("_id", "op", "ns", "command.comment", "command.q", "command.limit",
                                "command.multi", "command.upsert", "ninserted", "nMatched",
                                "nModified", "nUpserted", "ndeleted", "nreturned", "protocol")}
    for i, options in enumerate([
        {"profile": 2}, {"profile": 2, "filter": {"op": "query"}},
        {"profile": 1, "slowms": 0}, {"profile": 1, "slowms": -1},
        {"profile": 1, "slowms": -1, "sampleRate": 0},
        {"profile": 1, "slowms": 100000}, {"profile": 1, "filter": {}, "sampleRate": 0},
        *({"profile": 1, "filter": f} for f in [
            {"op": "insert"}, {"op": {"$in": ["update", "remove"]}},
            {"ns": DB + ".c", "nreturned": {"$gt": 0}}, {"command.comment": "read"},
            {"$expr": {"$gt": ["$millis", -1]}}, {"command.q._id": 3},
            {"$or": [{"op": "query"}, {"nModified": 1}]}, {"nMatched": 1}, {"nUpserted": 1},
        ])
    ]):
        setup = [RESET, {"dropDatabase": 1}, options, *actions, RESET]
        cases = [(f"history-{i}-{j}", {"find": HISTORY, "projection": shape,
                                       "sort": {"$natural": direction}, "batchSize": 2}, [])
                 for j, direction in enumerate([1, -1])]
        cases.append((f"indexes-{i}", {"listIndexes": HISTORY}, []))
        cases.append((f"stats-{i}", aggregate([{"$collStats": {"storageStats": {}}},
                      {"$project": {"capped": "$storageStats.capped", "nindexes": "$storageStats.nindexes",
                                    "count": "$storageStats.count", "maxSize": "$storageStats.maxSize"}}],
                      source=HISTORY), []))
        yield from capture_pipeline(address, client, DB, setup, cases)


def wire():
    for i, fields in enumerate([
        [("profile", -1)], [("slowms", 9), ("slowms", 3)],
        [("sampleRate", 1), ("sampleRate", None)], [("filter", {}), ("filter", {})],
        [("help", True), ("help", False)], [("comment", 1), ("comment", 2)],
        [("unknown", True), ("unknown", 1)], [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
    ]):
        body = rawdoc([("profile", -1), *fields, ("$db", DB)]).raw
        for flags in [0, 1]:
            yield f"raw-{i}-{flags}", frame(body, flags)
    for i, extra in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
        body = BSON.encode({**STATUS, **extra, "$db": DB})
        yield f"sequence-{i}", frame(body, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn.drop_database(DB)
        previous = conn[DB].command(STATUS)
        try:
            rows = capture_commands(address, client, DB, commands())
            rows.extend(activity(address, client))
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            conn[DB].command({**RESET, "slowms": previous["slowms"], "sampleRate": previous["sampleRate"]})
            conn.drop_database(DB)


def cursor_history(address, client):
    with client(address, appname="history-probe") as conn:
        db = conn[DB]
        conn.drop_database(DB)
        try:
            db.items.insert_many([{"_id": n} for n in range(5)])
            db.command({"profile": 2})
            assert len(list(db.items.find({}, batch_size=2))) == 5
            try:
                db.command({"find": "items", "filter": {"x": {"$nonsense": 1}}})
            except OperationFailure as error:
                assert error.code == 2
            else:
                raise AssertionError("invalid query succeeded")
            db.command({"profile": 0})
            history = list(db[HISTORY].find())
            assert [r["op"] for r in history] == ["query", "getmore", "getmore", "query"], history
            assert [r["nreturned"] for r in history[:3]] == [2, 2, 1]
            cursor = history[0]["cursorid"]
            assert cursor and all(r["cursorid"] == cursor for r in history[:3])
            assert history[2]["cursorExhausted"]
            assert history[3]["errCode"] == 2 and history[3]["errName"] == "BadValue"
            for row in history:
                assert row["appName"] == "history-probe" and row["client"] == "127.0.0.1"
                assert row["protocol"] == "op_msg" and row["millis"] >= 0 and row["responseLength"] > 0
                assert row["ts"] is not None and "_id" not in row
            assert HISTORY not in db.command({"dbHash": 1})["collections"]
            assert db.command({"validate": HISTORY, "full": True})["valid"]
        finally:
            conn.drop_database(DB)


def profiler_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        cursor_history(address, client)
    return checks + 1
