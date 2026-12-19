"""A selective index and a distinct sort index compete during find."""
from aggregation_replay import capture_pipeline, compare_pipeline

DB = "competing_sort_probe"
N = 29
ROWS = [
    {"_id": i * 7 % N, "n": i, "x": i * 12 % N, "a": [i, i+2]}
    for i in range(N)
]


def setup():
    yield {"insert": "ordered", "documents": ROWS}
    yield {"createIndexes": "ordered", "indexes": [
        {"name": "by_n", "key": {"n": -1}},
        {"name": "by_x", "key": {"x": 1}},
        {"name": "by_a", "key": {"a": 1}},
    ]}


def cases():
    # Different bounds exercise early EOF in both ordered and blocking plans.
    for field, sort in [("a", "n"), ("a", "_id"), ("n", "x"), ("n", "_id"),
                        ("_id", "n"), ("_id", "x"), ("x", "n"), ("x", "_id")]:
        for i, condition in enumerate([
            {"$eq": 10}, {"$gt": N}, {"$gt": 19}, {"$gte": 4}, {"$lt": 3},
            {"$in": [0, 2, 6, 10]}, {"$gte": 2, "$lt": 12},
        ]):
            for direction in (1, -1):
                for j, opts in enumerate([
                    {"batchSize": 0}, {"batchSize": 1}, {"batchSize": 2},
                    {"skip": 1, "limit": 3, "batchSize": 0},
                    {"skip": 5, "limit": 2, "batchSize": 2},
                    {"limit": 4, "batchSize": 4}, {"limit": 5},
                ]):
                    yield f"{field}-{sort}-{i}-{direction}-{j}", {
                        "find": "ordered", "filter": {field: condition}, "sort": {sort: direction},
                        "projection": {"_id": 1, "rid": {"$meta": "recordId"}}, **opts
                    }, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def competing_sorts_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
