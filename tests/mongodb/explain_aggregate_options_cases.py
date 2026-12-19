"""Aggregate explain options, validation and execution failures."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import aggregate, SKIP, LIMIT
from explain_aggregate_stages_cases import normalize
from explain_count_cases import SCHEMAS, prepare

DB = "explain_aggregate_options"


def options(name):
    for field, values in [
        ("cursor", [None, 0, 1, [], "string", {"batchSize": 3}, {"batchSize": -1},
                    {"batchSize": "x"}, {"batchSize": 0.5}, {"batchSize": None},
                    {"batchSize": True}, {"limit": 5}]),
        ("pipeline", [None, "bad", {}, [0], ["bad"], [{}], [1, {}], [{"invalid": 1}],
                      [{"$match": {}, "$skip": 1}]]),
        ("allowDiskUse", [True, False, None, 1, "str"]),
        ("bypassDocumentValidation", [None, True, False, 1, 0.25, -1, {}]),
        ("collation", [None, 1, 2.5, {}, {"locale": "simple"}, {"locale": "en"},
                       {"locale": 7}, {"typo": 1}]),
        ("hint", [None, 1, [], "", {}, "missing", "_id_", {"_id": 1}, {"key": 1},
                  {"$natural": -1}, {"$natural": 0}, {"$natural": "ascending"}]),
        ("let", [0, None, "", {"name": "a"}, {"Bad": 3}, {"a": "$n"}]),
        ("readConcern", [None, 1, [], {}, {"level": "local"}, {"level": "majority"},
                         {"level": "snapshot"}, {"level": 2}, {"level": "fake"}]),
        ("writeConcern", [None, 1, [], {}, {"w": 0}, {"w": 1}, {"w": "majority"}]),
        ("maxTimeMS", [None, -1, 0, 1.5, "bad", 30000]),
        ("comment", ["test", {"i": 2}, None]), ("typo", [False]),
    ]:
        for i, value in enumerate(values):
            yield f"{field}-{i}", {**aggregate(name, []), field: value}
    for i, stage in enumerate([
        {"$new": 1}, {"$limit": None}, {"$limit": -1}, {"$limit": 0},
        {"$limit": "bad"}, {"$limit": 1.5}, {"$skip": None}, {"$skip": -1},
        {"$skip": "bad"}, {"$skip": 0.5}, {"$match": None}, {"$match": {"$bad": 1}},
        {"$sort": 1}, {"$sort": {}}, {"$sort": {"n": 2}}, {"$project": {}},
        {"$project": "x"}, {"$project": {"k": 0, "n": 1}}, {"$set": 1},
        {"$set": {"x": {"$add": ["$n", 1]}}}, {"$match": {"$expr": {"$eq": [1, 1]}}},
        {"$sort": {"n": -1}}, {"$unwind": 1}, {"$unwind": {"path": "n"}},
        {"$out": 2}, {"$merge": 1},
    ]):
        yield f"stage-{i}", aggregate(name, [stage])
    for i, cmd in enumerate([
        {"aggregate": name, "pipeline": []}, {"aggregate": name}, {"aggregate": name, "cursor": {}},
        {"aggregate": name, "pipeline": [LIMIT], "writeConcern": {"w": 1}},
        aggregate(name, [LIMIT], hint="missing", readConcern={"level": "local"}),
        aggregate(name, [SKIP, LIMIT], allowDiskUse=True, cursor={"batchSize": 0}),
        aggregate(name, [{"$match": {"k": 2}}, LIMIT], collation={"locale": "simple"}),
        aggregate(name, [{"$match": {"n": 4}}, LIMIT], comment="test"),
        aggregate(name, [{"$project": {"v": "$$x"}}], let={"x": 42}),
        aggregate(name, [{"$merge": {"into": "out", "whenMatched": [{"$set": {"k": "$$new.k"}}]}}]),
        aggregate(name, [{"$merge": {"into": "out", "let": {"v": "$k"},
                                    "whenMatched": [{"$set": {"n": "$$v"}}]}}]),
    ]):
        yield f"command-{i}", cmd


def cases():
    for schema in [SCHEMAS[0], *SCHEMAS[2:]]:
        name = schema[0]
        setup = list(prepare(*schema))
        for label, command in options(name):
            yield f"{name}-{label}-outer", setup, {"explain": command, "verbosity": "executionStats"}
            setup = []
            yield f"{name}-{label}-inline", [], {**command, "explain": True}
        for i, value in enumerate([True, False, 1, None, [], {}, "bad"]):
            body = aggregate(name, [], explain=value)
            yield f"{name}-double-{i}", [], {"explain": body}
            if value is not False:
                yield f"{name}-boolean-{i}", [], body
            strict = {"apiVersion": "1", "apiStrict": True}
            yield f"{name}-strict-inline-{i}", [], {**body, **strict}
            yield f"{name}-strict-nested-{i}", [], {"explain": body, **strict}
        for i, expr in enumerate([{"$divide": ["$n", 0]}, {"$mod": ["$n", 0]},
                                  {"$size": "$k"}, {"$divide": [1, 0]}]):
            for field in ["$set", "$project"]:
                cmd = aggregate(name, [{field: {"calculated": expr}}])
                for level in ["queryPlanner", "executionStats", "allPlansExecution"]:
                    yield f"{name}-error-{i}-{field}-{level}", [], {"explain": cmd, "verbosity": level}

    for i, ns in enumerate([None, "", 0, 2, False, [], {}, 1, ".bad"]):
        yield f"namespace-{i}", [], {"explain": aggregate(ns, [])}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_aggregate_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
