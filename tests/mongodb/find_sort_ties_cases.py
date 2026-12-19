"""Find sort ordering with equal keys and bounded/short runs."""
from aggregation_replay import capture_pipeline, compare_pipeline

DB = "find_sort_ties"
COUNTS = (7, 16, 17, 20, 33, 64)


def setup():
    for count in COUNTS:
        yield {"insert": f"rows{count}", "documents": [
            {"_id": i, "same": 1, "mod": i % 3, "group": i // 3, "rev": count-i}
            for i in range(count)
        ]}
        yield {"createIndexes": f"rows{count}", "indexes": [{"key": {"rev": 1}, "name": "rev"}]}


def cases():
    for count in COUNTS:
        for key in ["same", "mod", "group"]:
            for direction in [1, -1]:
                for i, opts in enumerate([{}, {"limit": 1}, {"limit": 3}, {"limit": 18}, {"limit": count},
                                          {"skip": 3, "limit": 2}, {"limit": count-1, "skip": 1}]):
                    for j, hint in enumerate([{}, {"hint": "rev"}, {"hint": "rev", "returnKey": True}]):
                        yield f"{count}-{key}-{direction}-{i}-{j}", {
                            "find": f"rows{count}", "sort": {key: direction}, "projection": {"_id": 1},
                            "batchSize": 3, **opts, **hint,
                        }, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def find_sort_ties_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
