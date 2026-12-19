"""Collectionless explain consumes the expanded $documents queue on demand."""
from aggregation_replay import capture_commands, compare_pipeline
from bson import BSON, Int64
from explain_aggregate_cases import KEY, LIMIT, PROJECT, SKIP, SORT, plans
from explain_aggregate_stages_cases import (
    ADD, COMPUTE, KEY_MATCH, MERGE, OUT, PRESERVE, ROOT, SET, UNWIND,
)

DB = "explain_documents"
DATA = [{"_id": i, "n": 13 - i, "k": i % 3, "x": [i, 2, 3] if i % 2 else []}
        for i in range(9)]
DOCS = {"$documents": DATA}


def normalize(db, command, reply):
    if "stages" not in reply:
        return
    direct = "aggregate" in command
    body = command if direct else command["explain"]
    original = reply["command"]
    if direct:
        original.pop("lsid", None)
    assert BSON.encode(original) == BSON.encode({**body, "$db": db.name})
    assert reply["ok"] == 1 and reply["explainVersion"] == "1"
    execution = not direct and command.get("verbosity") != "queryPlanner"
    stages = reply["stages"]
    assert "$cursor" not in stages[0]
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


def specs():
    for i, data in enumerate([[], DATA[:1], DATA, [{"_id": 3, "k": 2}, {"n": 5}]]):
        for j, tail in enumerate([
            [], [PROJECT], [KEY], [ROOT], [SET], [COMPUTE], [UNWIND], [PRESERVE],
            [KEY_MATCH], [KEY_MATCH, PROJECT], [ADD, KEY_MATCH], [KEY_MATCH, ADD, LIMIT],
            [SKIP], [LIMIT], [SKIP, LIMIT], [LIMIT, SKIP], [SKIP, SKIP], [LIMIT, LIMIT],
            [SORT], [SORT, LIMIT], [SORT, SKIP, LIMIT], [SORT, PROJECT, LIMIT],
            [PROJECT, LIMIT], [ADD, SKIP, LIMIT], [UNWIND, LIMIT], [PRESERVE, LIMIT],
            [UNWIND, KEY_MATCH, SKIP], [UNWIND, {"$match": {"x": 2}}, LIMIT],
            [PROJECT, SKIP], [ROOT, SKIP], [ADD, {"$unset": "score"}],
            [{"$sample": {"size": 0}}], [{"$sample": {"size": 2}}],
            [SKIP, OUT], [LIMIT, MERGE], [OUT], [MERGE],
        ]):
            yield f"rows-{i}-{j}", [{"$documents": data}, *tail], {}
    for i, value in enumerate([
        None, False, True, 0, 1, 3.5, "", "array", "$missing", "$$unknown", "$$ROOT",
        {}, {"k": 1}, {"k": 0}, {"k": "$n"}, [None], [1], [False], [4.5],
        ["$missing"], [{"x": "$v"}], [{"x": {"$add": [1, 2]}}],
        [{"$literal": {"x": 5}}], {"$literal": 3}, {"$literal": DATA},
        {"$concatArrays": [DATA[:3], DATA[3:]]}, {"$add": [1, 2]},
        [{"x": {"$divide": [1, 0]}}], [*DATA[:3], "bad"], [None, *DATA],
    ]):
        for j, tail in enumerate([[], [LIMIT], [SKIP], [{"$sample": {"size": 0}}]]):
            yield f"value-{i}-{j}", [{"$documents": value}, *tail], {}
    for i, opts in enumerate([
        {"let": {"rows": DATA}}, {"let": {"rows": {"$literal": DATA}}},
        {"let": {"rows": []}}, {"let": {"rows": [1]}}, {"let": {"rows": 4}},
        {"allowDiskUse": False}, {"cursor": {"batchSize": 0}}, {"hint": "absent"},
        {"hint": {"x": 1}}, {"collation": {"locale": "en", "strength": 1}},
    ]):
        source = {"$documents": "$$rows"} if "let" in opts else DOCS
        yield f"options-{i}", [source, KEY_MATCH, SORT, LIMIT], opts
    for i, pipe in enumerate([
        [], [PROJECT], [KEY_MATCH], [UNWIND], [SORT], [LIMIT], [SKIP],
        [DOCS, DOCS], [DOCS, LIMIT, DOCS], [KEY_MATCH, DOCS], [LIMIT, DOCS],
        [DOCS, {"$unknown": 5}], [{"$bad": {}}, DOCS],
    ]):
        yield f"invalid-{i}", pipe, {}


def cases():
    yield "setup", [{"create": "sink"}, {"insert": "sink", "documents": [
        {"_id": "placeholder"}]}], {"count": "sink"}
    for label, body in plans(1, specs()):
        yield label, [], body
    for label, body in plans("sink", [("docs", [DOCS], {}), ("misplaced", [LIMIT, DOCS], {})]):
        yield label, [], body
    yield "unchanged", [], {"distinct": "sink", "key": "_id"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, cases(), normalize)
            assert list(conn[DB].sink.find()) == [{"_id": "placeholder"}]
            return records
        finally:
            conn.drop_database(DB)


def explain_documents_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
