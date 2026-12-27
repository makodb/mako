"""Candidate plans, record intersections, result limits and trial counters."""
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import NAMED
from explain_count_cases import prepare
from text_explain_cases import normalize

DB = "explain_trials"
LEVELS = ["queryPlanner", "executionStats", "allPlansExecution"]
PAIRS = [
    {"k": 1, "n": 2}, {"k": 1, "n": 3}, {"k": 1, "n": 1}, {"k": 1, "n": 8},
    {"k": 3, "n": 3}, {"k": 0, "n": 100}, {"k": 1, "n": {"$gt": 3}},
    {"k": {"$gte": 1}, "n": 12}, {"k": {"$gt": 0}, "n": {"$lte": 10}},
    {"n": {"$in": [3, 5, 9]}, "k": 1}, {"n": {"$gte": 3, "$lt": 9}, "k": {"$in": [0, 2]}},
]
MULTI = [
    {"k": 1, "x": i} for i in range(4)
] + [
    {"k": 2, "x": 0}, {"k": 0, "x": 1}, {"x": {"$lt": 3, "$gt": 1}},
    {"x": {"$gt": 0, "$lt": 2}}, {"x": {"$gte": 0, "$lte": 1}},
    {"k": {"$gte": 1}, "x": 1}, {"k": 1, "x": {"$gt": 0}},
    {"k": {"$lte": 2}, "x": {"$gt": 1}}, {"k": 1, "x": {"$gt": 0, "$lt": 2}},
]


def cases():
    for i, (keys, queries) in enumerate([
        ([{"k": 1}, {"n": 1}], PAIRS),
        ([{"n": -1}, {"k": 1}], PAIRS),
        ([{"k": 1}, {"x": 1}], MULTI),
        ([{"x": -1}, {"k": -1}], MULTI),
    ]):
        for j, options in enumerate([{}, {"clusteredIndex": NAMED}]):
            name = f"t{i}_{j}"
            indexes = [{"name": f"idx{k}", "key": key} for k, key in enumerate(keys)]
            setup = list(prepare(name, options, True, indexes))
            for q, query in enumerate(queries):
                for cmd, request in enumerate([
                    {"count": name}, {"count": name, "skip": 1, "limit": 2},
                    {"distinct": name, "key": "k"}, {"distinct": name, "key": "_id"},
                ]):
                    for l, level in enumerate(LEVELS):
                        body = {"explain": {**request, "query": query}, "verbosity": level}
                        yield f"{name}-{q}-{cmd}-{l}", setup, body
                        setup = []

    # With more than 101 matches, the winner still has unread entries
    # when the trial result budget is reached. A count limit can stop
    # within its buffer or after the next scan step.
    for i, options in enumerate([{}, {"clusteredIndex": NAMED}]):
        name = f"large{i}"
        indexes = [{"key": {"k": 1}, "name": "cat"}, {"key": {"n": 1}, "name": "rank"}]
        docs = [{"_id": j, "k": 1, "n": 1, "x": j % 4} for j in range(20, 320)]
        setup = list(prepare(name, options, True, []))
        setup.extend([{"insert": name, "documents": docs}, {"createIndexes": name, "indexes": indexes}])
        reads = []
        for q, query in enumerate([{"k": 1, "n": 1}, {"k": {"$gte": 1}, "n": {"$lte": 1}},
                                   {"k": 1, "n": 1, "x": {"$lt": 3}}]):
            for c, request in enumerate([
                {"count": name}, {"count": name, "skip": 1, "limit": 5},
                {"count": name, "skip": 100, "limit": 1}, {"count": name, "skip": 99, "limit": 4},
                {"count": name, "skip": 300}, {"distinct": name, "key": "k"},
                {"distinct": name, "key": "x"},
            ]):
                command = {**request, "query": query}
                for l, level in enumerate(LEVELS):
                    yield f"{name}-{q}-{c}-{l}", setup, {"explain": command, "verbosity": level}
                    setup = []
                reads.append((f"{name}-{q}-{c}-run", [], command))
        # Keep explain cases cold, since executing a read can promote its winning plan.
        yield from reads


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_trials_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
