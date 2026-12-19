"""A literal identifier lookup can feed a computed projection directly."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import aggregate
from explain_aggregate_stages_cases import normalize as aggregation
from explain_count_cases import NAMED, SIMPLE, WEAK, prepare
from text_explain_cases import normalize as query_result

DB = "explain_point_projections"


def normalize(db, command, reply):
    if "aggregate" in command["explain"]:
        aggregation(db, command, reply)
    else:
        query_result(db, command, reply)


def shapes(name, predicate, projection, extra):
    pipeline = [{"$match": predicate}]
    options = dict(extra)
    for key in ["sort", "skip", "limit"]:
        if key in options:
            pipeline.append({"$" + key: options.pop(key)})
    pipeline.append({"$project": projection})
    yield {"find": name, "filter": predicate, "projection": projection, **extra}
    yield aggregate(name, pipeline, **options)


def cases():
    projections = [{"n": 1}, {"a": "$k"}, {"v": {"$add": ["$n", 1]}, "_id": False},
                   {"a": "$$ROOT"}, {"a": {"$literal": 4}}, {"k": 0},
                   {"a.b": 1}, {"a.b": "$k"}, {"_id": "$n", "k": True}]
    for i in range(4):
        name = f"p{i}"
        create = {"collation": WEAK} if i % 2 else {}
        if i > 1:
            create["clusteredIndex"] = NAMED
        setup = list(prepare(name, create, True, []))
        for j, value in enumerate([5, {"$eq": 5}, {"$in": [5]}, 88, "a", {"$eq": "a"}]):
            for k, projection in enumerate(projections):
                for t, extra in enumerate([{}, {"limit": 2}, {"skip": 1}, {"sort": {"n": -1}},
                                            {"sort": {"_id": -1}}, {"collation": SIMPLE if i % 2 else WEAK}]):
                    for op, body in enumerate(shapes(name, {"_id": value}, projection, extra)):
                        level = "allPlansExecution" if t % 2 else "executionStats"
                        yield f"{name}-{j}-{k}-{t}-{op}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_point_projections_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
