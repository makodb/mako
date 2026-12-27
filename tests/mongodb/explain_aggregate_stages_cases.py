"""Cursor plans, classic aggregation stages and read-only output simulation."""
from aggregation_replay import capture_commands, compare_pipeline
from bson import BSON, Int64
from explain_aggregate_cases import (
    BY_ID, BY_KEY, KEY, LIMIT, PROJECT, SKIP, SORT, normalize as optimized, plans,
)
from explain_count_cases import SCHEMAS, prepare
from text_explain_cases import normalize as query_result

DB = "explain_aggregate_stages"
ADD = {"$addFields": {"score": 5}}
SET = {"$set": {"z": {"$add": ["$n", 1]}}}
UNWIND = {"$unwind": "$x"}
PRESERVE = {"$unwind": {"path": "$x", "preserveNullAndEmptyArrays": True,
                        "includeArrayIndex": "i"}}
ROOT = {"$replaceWith": "$$ROOT"}
KEY_MATCH = {"$match": {"k": 2}}
COMPUTE = {"$project": {"_id": 0, "v": {"$add": ["$n", 1]}}}
OUT = {"$out": "sink"}
MERGE = {"$merge": "sink"}


def normalize(db, command, reply):
    if "stages" not in reply:
        optimized(db, command, reply)
        return
    direct = "aggregate" in command
    original = reply["command"]
    if direct:
        original.pop("lsid", None)
    nested = command if direct else command["explain"]
    assert BSON.encode(original) == BSON.encode({**nested, "$db": db.name})
    assert reply["ok"] == 1 and reply["explainVersion"] == "1"
    execution = not direct and command.get("verbosity") != "queryPlanner"
    stages = reply["stages"]
    cursor = stages[0]["$cursor"]
    assert "optimizedPipeline" not in cursor["queryPlanner"]
    assert ("executionStats" in cursor) == execution
    cursor.update(explainVersion=reply["explainVersion"], ok=reply["ok"], command=original)
    query_result(db, {"explain": nested, "verbosity": command.get("verbosity")}, cursor)
    for stage in stages:
        assert ("nReturned" in stage) == execution
        if execution:
            assert isinstance(stage["nReturned"], Int64)
            assert isinstance(stage.pop("executionTimeMillisEstimate"), Int64)
            if "$sort" in stage:
                assert stage.pop("totalDataSizeSortedBytesEstimate") >= 0
                assert stage.pop("spilledDataStorageSize") >= 0
    reply.clear()
    reply.update(stages=stages, command=original)


def pipelines():
    for i, start in enumerate([
        [], [KEY_MATCH], [{"$match": {"_id": 1}}], [{"$match": {"n": {"$gte": 12}}}],
        [BY_ID, LIMIT], [BY_KEY, SKIP, LIMIT], [SORT, LIMIT], [PROJECT],
    ]):
        for j, stage in enumerate([ADD, SET, ROOT, UNWIND, PRESERVE, OUT, MERGE]):
            yield f"suffix-{i}-{j}", [*start, stage], {}
    for i, pipe in enumerate([
        [SET, PROJECT], [ADD, KEY], [SET, {"$project": {"z": 1}}],
        [SET, KEY_MATCH], [SET, {"$match": {"z": {"$gt": 10}}}],
        [ADD, {"$match": {"score": 5}}], [ADD, {"$unset": "score"}],
        [ADD, SKIP, LIMIT], [LIMIT, SORT], [SKIP, SORT, LIMIT],
        [LIMIT, SORT, SKIP, LIMIT], [SORT, COMPUTE], [LIMIT, COMPUTE],
        [SET, SORT, LIMIT], [ADD, SET, ROOT], [ROOT, KEY_MATCH],
        [UNWIND, LIMIT], [PRESERVE, LIMIT], [UNWIND, SKIP, LIMIT], [PRESERVE, SKIP, LIMIT],
        [UNWIND, {"$match": {"x": 2}}], [PRESERVE, {"$match": {"i": 1}}],
        [UNWIND, KEY_MATCH], [PRESERVE, SORT], [UNWIND, {"$sort": {"x": 1}}],
        [UNWIND, ADD, LIMIT], [PRESERVE, SET, SKIP, LIMIT, PROJECT],
        [UNWIND, {"$project": {"_id": 0, "x": 1}}], [SET, {"$project": {"x": 1}}],
        [KEY_MATCH, ADD, KEY], [SET, OUT], [UNWIND, MERGE], [UNWIND, LIMIT, OUT],
        [{"$out": {"db": DB, "coll": "sink"}}],
        [{"$merge": {"into": {"db": DB, "coll": "sink"}, "on": "_id",
                     "whenMatched": "replace", "whenNotMatched": "discard"}}],
        [{"$merge": {"into": "sink", "whenMatched": "keepExisting"}}],
        [{"$sample": {"size": 4}}], [{"$sample": {"size": 0}}],
        [{"$project": {"_id": 0, "result": {"$literal": "constant"}}}],
    ]):
        yield f"pipeline-{i}", pipe, {}


def cases():
    yield "create-sink", [{"create": "sink"}, {"insert": "sink", "documents": [
        {"_id": "placeholder"}]}], {"count": "sink"}
    for schema in SCHEMAS:
        setup = list(prepare(*schema))
        for label, body in plans(schema[0], pipelines()):
            yield label, setup, body
            setup = []
        yield f"still-intact-{schema[0]}", [], {"distinct": "sink", "key": "_id"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, cases(), normalize)
            assert list(conn[DB].sink.find()) == [{"_id": "placeholder"}]
            return records
        finally:
            conn.drop_database(DB)


def explain_aggregate_stages_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
