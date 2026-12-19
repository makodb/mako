"""Literal and explicit identifier equality, with an independent query collation."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import aggregate, normalize as aggregation
from explain_count_cases import NAMED, SIMPLE, WEAK, prepare
from explain_trials_cases import LEVELS
from text_explain_cases import normalize as query_result

DB = "explain_point_collations"


def normalize(db, command, reply):
    if "aggregate" in command["explain"]:
        aggregation(db, command, reply)
    else:
        query_result(db, command, reply)


def shapes(name, predicate, collation):
    options = {"collation": collation}
    for sort, projection in [
        (None, None), (None, {"n": 1}), ({"n": 1}, None),
        ({"n": 1}, {"n": 1}), ({"_id": -1}, None),
    ]:
        pipeline = [{"$match": predicate}]
        find = {"find": name, "filter": predicate, **options}
        if sort:
            pipeline.append({"$sort": sort})
            find["sort"] = sort
        if projection:
            pipeline.append({"$project": projection})
            find["projection"] = projection
        yield find
        yield aggregate(name, pipeline, **options)
    yield {"count": name, "query": predicate, **options}
    yield {"distinct": name, "query": predicate, "key": "n", **options}


def cases():
    for i in range(4):
        name = f"c{i}"
        create = {"collation": WEAK} if i % 2 else {}
        if i > 1:
            create["clusteredIndex"] = NAMED
        setup = list(prepare(name, create, True, []))
        for j, value in enumerate([5, {"$eq": 5}, 88, "a", {"$eq": "a"}, True, {"sub": 1}]):
            for k, body in enumerate(shapes(name, {"_id": value}, SIMPLE if i % 2 else WEAK)):
                for level in LEVELS:
                    yield f"point{i}-{j}-{k}-{level}", setup, {"explain": body, "verbosity": level}
                    setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_point_collations_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
