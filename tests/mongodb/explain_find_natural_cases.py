"""EOF and natural find plans, including the effect of an explicit batch size."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_count_cases import NAMED, prepare
from text_explain_cases import normalize

DB = "explain_find_natural"


def cases():
    queries = [{}, {"k": 1}, {"_id": 6}, {"_id": {"$eq": 6}}, {"_id": {"$in": [6]}},
               {"_id": {"$gt": 2, "$lte": 8}}, {"_id": {"$ne": 1}}, {"_id": "a"},
               {"k": {"$in": []}}, {"_id": {"$in": []}}, {"$alwaysFalse": 1},
               {"k": 1, "n": 3}, {"k": {"$lte": 2}, "_id": 3}]
    options = [{}, {"batchSize": 0}, {"batchSize": 120, "projection": {"n": True}},
               {"batchSize": 1, "sort": {"_id": -1}}, {"batchSize": 5, "sort": {"n": 1}},
               {"batchSize": 0, "limit": 3, "skip": 1, "sort": {"k": -1, "n": 1}},
               {"projection": {"a": "$k"}}, {"projection": {"k": 1, "_id": False}},
               {"limit": 3, "skip": 1}, {"singleBatch": True}]
    for name, schema in [("absent", None), ("plain", {}), ("cluster", {"clusteredIndex": NAMED})]:
        setup = list(prepare(name, schema, True, [])) or [{"dropDatabase": 1}]
        for j, query in enumerate(queries):
            for k, opt in enumerate(options):
                for i, order in enumerate([None, 1, -1] if "sort" not in opt else [None]):
                    body = {"find": name, "filter": query, **opt}
                    if order:
                        body["sort"] = {"$natural": order}
                    for level in ["queryPlanner", "allPlansExecution"]:
                        yield f"{name}-{j}-{k}-{i}-{level}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_find_natural_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
