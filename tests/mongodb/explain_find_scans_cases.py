"""Find scan metadata and BSON counters including skipped keys and early stops."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_count_cases import INDEX, prepare
from text_explain_cases import normalize

DB = "explain_find_scans"


def requests(name, indexed):
    queries = [{}, {"k": 1}, {"n": 3}, {"k": 99}, {"k": {"$lt": 1}},
               {"_id": {"$gt": 2}}, {"_id": {"$gte": 2, "$lt": 9}},
               {"_id": {"$lte": 2}, "k": 1}, {"_id": {"$in": [3, 6, 9]}},
               {"_id": 2}, {"_id": {"$eq": 2}}, {"_id": {"$ne": 6}}, {"_id": "a"},
               {"_id": {"$gte": 3, "$lte": 3}}]
    options = [
        {}, {"limit": 3}, {"skip": 2}, {"limit": 3, "skip": 2},
        {"batchSize": 0, "singleBatch": True}, {"projection": {"n": 1, "_id": False}},
        {"projection": {"_id": 1}}, {"projection": {"_id": 0, "k": 1}},
        {"projection": {"y": "$n"}, "limit": 3}, {"projection": {"k": 0}},
        {"sort": {"_id": -1}}, {"sort": {"_id": 1}, "skip": 2, "limit": 3},
        {"sort": {"n": -1}}, {"sort": {"k": 1, "n": -1}, "limit": 2, "skip": 1},
        {"batchSize": 5}, {"batchSize": 1, "limit": 1},
        {"batchSize": 0, "sort": {"_id": -1}}, {"batchSize": 2, "projection": {"_id": 1}},
    ]
    for j, q in enumerate(queries):
        for k, opts in enumerate(options):
            for t, hint in enumerate(([None, {"$natural": 1}, {"$natural": -1}, "_id_"] if not indexed
                                      else ["category", {"k": 1}])):
                body = {"find": name, "filter": q, **opts}
                if hint:
                    body["hint"] = hint
                yield f"{name}-{j}-{k}-{t}", body


def cases():
    for name, populated, indexed in [("empty", False, False), ("rows", True, False),
                                      ("keyed", True, True), ("other", False, True)]:
        setup = list(prepare(name, {}, populated, [INDEX] if indexed else []))
        for i, (label, body) in enumerate(requests(name, indexed)):
            for level in ["allPlansExecution", "queryPlanner"] if i % 3 == 0 else ["executionStats"]:
                yield label + "-" + level, setup, {"explain": body, "verbosity": level}
                setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_find_scans_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
