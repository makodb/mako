"""Projected aggregate scans compete with ordered intersections and whole-index sorts."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import BY_ID, BY_KEY, ID, KEY, LIMIT, PROJECT, SKIP, SORT, aggregate
from explain_aggregate_stages_cases import ADD, SET, UNWIND, normalize
from explain_count_cases import INDEX, prepare
from explain_trials_cases import LEVELS

DB = "explain_aggregate_pairs"
BY_N = {"key": {"n": 1}, "name": "position"}
PRIMARY = [
    {"_id": 3, "k": 1}, {"_id": 8, "k": 1}, {"_id": 8, "k": 0},
    {"_id": "a", "k": 2}, {"k": 2, "_id": 9}, {"_id": 9, "k": 0},
    {"_id": {"$gte": 2}, "k": 0}, {"_id": {"$lt": 8}, "k": 2},
    {"_id": 8, "k": {"$gt": 0}}, {"_id": 6, "k": {"$gte": 1}},
]
SECONDARY = [
    {"k": 1, "n": 2}, {"k": 1, "n": 3}, {"k": 0, "n": 1},
    {"n": 0, "k": 2}, {"k": 3, "n": 3}, {"k": 1, "n": 11},
    {"n": {"$gte": 6}, "k": 1}, {"n": 4, "k": {"$gt": 1}},
    {"n": 7, "k": 1, "x": 2}, {"n": 2, "k": 1, "x": 1},
]


def cases():
    for i, (indexes, queries) in enumerate([
        ([INDEX], PRIMARY), ([INDEX, BY_N], SECONDARY), ([BY_N, INDEX], SECONDARY),
    ]):
        name = f"pair{i}"
        setup = list(prepare(name, {}, True, indexes))
        for j, query in enumerate(queries):
            for k, order in enumerate([[], [BY_KEY], [SORT], [BY_ID] if not i else [{"$sort": {"x": 1}}]]):
                for t, tail in enumerate([
                    [], [LIMIT], [PROJECT], [PROJECT, LIMIT], [SKIP, LIMIT, PROJECT],
                    [ID], [KEY], [ADD], [PROJECT, SET], [UNWIND, LIMIT],
                ]):
                    body = aggregate(name, [{"$match": query}, *order, *tail])
                    for level in LEVELS:
                        yield f"{name}-{j}-{k}-{t}-{level}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_aggregate_pairs_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
