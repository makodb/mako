"""DISTINCT_SCAN seeks, covered projections, document fetches and fallback plans."""
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import NAMED
from clustered_reads_cases import INDEX
from collation_indexes_cases import WEAK
from explain_count_cases import SCHEMAS, prepare
from text_explain_cases import normalize

DB = "explain_distinct"
EXTRA = [
    ("desc", {}, True, [{"key": {"k": -1}, "name": "category"}]),
    ("array", {}, True, [{"key": {"x": 1}, "name": "category"}]),
    ("compound", {}, True, [{"key": {"k": 1, "n": -1}, "name": "category"}]),
    ("locale", {"collation": WEAK}, True, [INDEX]),
]


def requests():
    for i, key in enumerate(["k", "_id", "n", "x", "missing"]):
        for j, query in enumerate([{}, {"_id": 1}, {"_id": 999}, {"_id": {"$eq": 2}}, {"_id": {"$gte": 1}},
                                   {"_id": {"$in": [1, 8, 9]}}, {"_id": {"$gt": 1, "$lt": 8}},
                                   {"k": 1}, {"k": {"$in": [1, 2]}}, {"k": {"$gt": 0}},
                                   {"k": {"$lt": 2}}, {"n": 3}, {"k": 1, "n": 2},
                                   {"k": 2, "n": {"$gte": 2}}, {"x": 1}, {"x": {"$in": [1, 2]}},
                                   {"k": {"$in": []}}]):
            yield f"filter-{i}-{j}", {"key": key, "query": query}
    for i, hint in enumerate(["_id_", "tenant", {"_id": 1}, {"$natural": 1}, {"$natural": -1},
                              {"k": 1}, "category", "absent"]):
        for j, query in enumerate([{}, {"_id": 1}, {"k": 2}, {"k": {"$gte": 1}}, {"n": 2}]):
            for k, key in enumerate(["k", "_id"]):
                yield f"hint-{i}-{j}-{k}", {"key": key, "query": query, "hint": hint}
    for i, fields in enumerate([{}, {"key": None}, {"key": 1}, {"key": ""}, {"key": "a..b"},
                                {"key": "k", "extra": 1}, {"query": None, "key": "k"},
                                {"query": {"$invalid": 1}, "key": "k"}, {"query": [], "key": "k"},
                                {"hint": None, "key": "k"}, {"key": "k", "hint": {"$natural": 0}},
                                {"writeConcern": {"w": 1}, "key": "k"}, {"key": "k", "mirrored": 3}]):
        yield f"fields-{i}", fields


def cases():
    for schema in [*SCHEMAS, *EXTRA]:
        name = schema[0]
        setup = list(prepare(*schema))
        for i, (label, fields) in enumerate(requests()):
            query = {"distinct": name, **fields}
            mode = "allPlansExecution" if i % 2 else "executionStats"
            yield f"{name}-{label}", setup, {"explain": query, "verbosity": mode}
            setup = []
            if i % 4 == 0:
                yield f"{name}-plan-{label}", [], {"explain": query, "verbosity": "queryPlanner"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_distinct_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
