"""Optimized aggregate plans and actual keys, fetches and limit stops."""
from aggregation_replay import capture_commands, compare_pipeline
from bson import BSON
from explain_count_cases import QUERIES, SCHEMAS, prepare
from text_explain_cases import normalize as query_result

DB = "explain_aggregate"
SKIP = {"$skip": 2}
LIMIT = {"$limit": 3}
SORT = {"$sort": {"n": -1}}
BY_KEY = {"$sort": {"k": -1}}
BY_ID = {"$sort": {"_id": -1}}
PROJECT = {"$project": {"n": 1}}
KEY = {"$project": {"k": 1, "_id": 0}}
ID = {"$project": {"_id": 1}}


def normalize(db, command, reply):
    if "queryPlanner" not in reply:
        return
    direct = "aggregate" in command
    nested = command if direct else command["explain"]
    if direct:
        # PyMongo adds an implicit session to the top-level request.
        reply["command"].pop("lsid", None)
    assert reply["queryPlanner"]["optimizedPipeline"] is True
    assert ("executionStats" in reply) == (
        not direct and command.get("verbosity") != "queryPlanner"
    )
    original = reply["command"]
    assert BSON.encode(original) == BSON.encode({**nested, "$db": db.name})
    query_result(db, {"explain": nested, "verbosity": command.get("verbosity")}, reply)
    reply.update(optimizedPipeline=True, command=original)


def pipelines():
    for i, query in enumerate(QUERIES):
        for j, suffix in enumerate([
            [], [LIMIT], [SKIP, LIMIT], [PROJECT], [SORT, LIMIT], [BY_ID, LIMIT],
        ]):
            yield f"query-{i}-{j}", [{"$match": query}, *suffix], {}
    for i, order in enumerate([[], [SORT], [BY_KEY], [BY_ID]]):
        for j, tail in enumerate([
            [SKIP], [SKIP, LIMIT], [LIMIT, SKIP], [LIMIT, {"$skip": 4}],
            [PROJECT], [PROJECT, SKIP, LIMIT], [KEY], [KEY, LIMIT], [ID],
            [{"$unset": "n"}], [{"$project": {"n": 1, "k": 1, "_id": 0}}],
        ]):
            yield f"order-{i}-{j}", order + tail, {}
    for i, pipe in enumerate([
        [], [SKIP, SKIP], [SKIP, LIMIT, SKIP, LIMIT], [LIMIT, LIMIT],
        [SORT, {"$match": {"k": 0}}], [SORT, BY_KEY], [BY_KEY, BY_ID],
        [{"$match": {"k": 1}}, KEY], [{"$match": {"k": {"$lt": 2}}}, SKIP, LIMIT, KEY],
        [{"$match": {"_id": 1}}, PROJECT, LIMIT], [{"$project": {"a.b": 1}}],
        [{"$project": {"x": "$n"}}], [{"$project": {"_id": 0, "x": {"$add": ["$n", 2]}}}],
        [{"$project": {"n": 0, "_id": 0}}], [{"$unset": ["a.b", "k"]}],
    ]):
        yield f"shape-{i}", pipe, {}
    for i, hint in enumerate([{"$natural": 1}, {"$natural": -1}, {"_id": 1}, "category"]):
        for j, pipe in enumerate([[], [{"$match": {"_id": 2}}], [SORT, LIMIT],
                                  [{"$match": {"k": 1}}, SKIP, LIMIT]]):
            yield f"hint-{i}-{j}", pipe, {"hint": hint}


def aggregate(name, pipe, **options):
    return {"aggregate": name, "pipeline": pipe, "cursor": {}, **options}


def plans(name, specs):
    for i, (label, pipe, opts) in enumerate(specs):
        body = aggregate(name, pipe, **opts)
        yield f"{name}-{label}-execution", {"explain": body, "verbosity": "executionStats"}
        if i % 3 == 0:
            yield f"{name}-{label}-direct", {**body, "explain": True}
        else:
            level = "allPlansExecution" if i % 3 == 1 else "queryPlanner"
            yield f"{name}-{label}-{level}", {"explain": body, "verbosity": level}


def cases():
    for schema in SCHEMAS:
        setup = list(prepare(*schema))
        for label, body in plans(schema[0], pipelines()):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_aggregate_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
