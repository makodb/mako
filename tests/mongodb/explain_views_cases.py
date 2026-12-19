"""Expanded commands, namespaces and plan execution on simple and nested views."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import KEY, LIMIT, PROJECT, SKIP, SORT, BY_ID, BY_KEY, plans
from explain_aggregate_stages_cases import ADD, SET, ROOT, UNWIND, MERGE, OUT, normalize as stages
from explain_count_cases import INDEX, NAMED, SIMPLE, WEAK, prepare
from text_explain_cases import normalize as query_result

DB = "explain_views"
FILTER = {"$match": {"k": 1}}
N = {"$match": {"n": {"$gte": 8}}}
VIEWS = [
    ("plain", "source", [], None),
    ("category", "source", [FILTER], None),
    ("nested", "category", [PROJECT], None),
    ("changed", "source", [SET], None),
    ("suffix", "category", [ADD], None),
    ("expanded", "source", [UNWIND], None),
    ("limited", "source", [BY_ID, LIMIT], None),
    ("keyed", "clustered", [N], None),
    ("empty", "missing", [], None),
    ("locale", "source", [], WEAK),
    ("localized", "locale", [SET], WEAK),
]


def normalize(db, command, reply):
    if "explainVersion" not in reply:
        return
    expanded = reply["command"]
    assert "$db" not in expanded and expanded["aggregate"] in {"source", "clustered", "missing"}
    assert list(expanded)[:3] == ["aggregate", "pipeline", "cursor"]
    # Compare all bytes of the expanded command. For the ordinary explain
    # normalizer, use this resolved namespace to validate the planner.
    body = {"explain": expanded, "verbosity": command.get("verbosity", "queryPlanner")}
    reply["command"] = {**expanded, "$db": db.name}
    if "stages" in reply:
        stages(db, body, reply)
    else:
        assert reply["queryPlanner"]["optimizedPipeline"] is True
        query_result(db, body, reply)
        reply["optimizedPipeline"] = True
    reply["command"] = expanded


def pipelines():
    for i, tail in enumerate([
        [], [FILTER], [N], [SKIP, LIMIT], [LIMIT], [PROJECT], [KEY], [ADD], [SET],
        [ROOT], [UNWIND], [SORT], [BY_ID], [BY_KEY], [N, LIMIT], [FILTER, LIMIT],
        [FILTER, PROJECT, LIMIT], [SORT, SKIP, LIMIT], [PROJECT, ADD, LIMIT],
        [{"$match": {"_id": 4}}], [{"$match": {"_id": "a"}}],
        [{"$project": {"_id": 0, "x": "$n"}}], [{"$unset": "n"}],
        [OUT], [MERGE],
    ]):
        yield f"pipe-{i}", tail, {}
    for i, opts in enumerate(options() + [
        {"cursor": {"batchSize": 0}}, {"cursor": {"batchSize": 1}},
        {"bypassDocumentValidation": False}, {"allowDiskUse": True, "maxTimeMS": 13000,
        "bypassDocumentValidation": True, "readConcern": {"level": "local"}, "hint": "_id_",
        "cursor": {"batchSize": 7}, "let": {"x": 2}, "comment": "a"},
    ]):
        yield f"opts-{i}", [N, LIMIT], opts


def options():
    return [{"hint": val} for val in ["_id_", "category", {"k": 1}, {"$natural": -1}, "bad"]] + [
        {"allowDiskUse": True}, {"allowDiskUse": False}, {"collation": SIMPLE},
        {"collation": WEAK}, {"let": {"y": 5}}, {"comment": "query"}, {"maxTimeMS": 25000},
        {"maxTimeMS": 0}, {"readConcern": {"level": "local"}}, {"readConcern": {}},
    ]


def finds():
    for i, predicate in enumerate([{}, {"k": 2}, {"_id": 3}, {"n": {"$gt": 1}}]):
        for j, opts in enumerate([
            {}, {"skip": 2, "limit": 4}, {"sort": {"n": -1}, "skip": 1, "limit": 2},
            {"projection": {"n": 1}}, {"sort": {"_id": 1}, "limit": 2, "projection": {"k": 1}},
            {"sort": {"$natural": -1}}, {"sort": {"k": 1}},
        ]):
            yield f"find-{i}-{j}", {"filter": predicate, **opts}
    for i, opts in enumerate(options() + [
        {"batchSize": 0}, {"batchSize": 1}, {"limit": 1, "singleBatch": True},
        {"limit": 3, "singleBatch": True}, {"returnKey": True}, {"showRecordId": True},
        {"tailable": True}, {"min": {"n": 1}}, {"max": {"k": 5}}, {"noCursorTimeout": True},
        {"allowPartialResults": True}, {"allowDiskUse": True, "hint": "_id_", "let": {},
        "maxTimeMS": 20000, "readConcern": {"level": "local"}, "comment": "tag"},
    ]):
        yield f"find-opts-{i}", {"filter": {"n": 3}, **opts}


def cases():
    setup = [*prepare("source", {}, True, [INDEX]),
             *prepare("clustered", {"clusteredIndex": NAMED}, True, [INDEX]),
             {"create": "sink"}, {"insert": "sink", "documents": [{"_id": "intact"}]}]
    for name, base, prefix, collation in VIEWS:
        opts = {"collation": collation} if collation else {}
        setup.append({"create": name, "viewOn": base, "pipeline": prefix, **opts})
        for label, command in plans(name, pipelines()):
            yield label, setup, command
            setup = []
        for i, (label, options) in enumerate(finds()):
            for level in ["executionStats", "allPlansExecution" if i % 2 else "queryPlanner"]:
                yield f"{name}-{label}-{level}", [], {
                    "explain": {"find": name, **options}, "verbosity": level,
                }
    yield "unchanged", [], {"distinct": "sink", "key": "_id"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, cases(), normalize)
            assert list(conn[DB].sink.find()) == [{"_id": "intact"}]
            return records
        finally:
            conn.drop_database(DB)


def explain_views_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
