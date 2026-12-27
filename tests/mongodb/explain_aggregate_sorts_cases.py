"""Compare completed and partially executed competing aggregation plans."""
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import NAMED
from explain_aggregate_cases import aggregate, normalize
from explain_count_cases import prepare
from explain_trials_cases import LEVELS

DB = "explain_aggregate_sorts"
FILTERS = [
    {"k": 1}, {"k": 0}, {"k": 4}, {"k": {"$gte": 1}},
    {"k": {"$in": [0, 1]}}, {"k": 0, "a": 2}, {"k": 1, "x": 1},
]


def requests(name, field, limits):
    for i, query in enumerate(FILTERS):
        for direction in [1, -1]:
            for j, (skip, limit) in enumerate(limits):
                pipe = [{"$match": query}, {"$sort": {field: direction}}]
                if skip:
                    pipe.append({"$skip": skip})
                if limit:
                    pipe.append({"$limit": limit})
                for level in LEVELS:
                    yield f"{name}-{field}-{i}-{direction}-{j}-{level}", {
                        "explain": aggregate(name, pipe), "verbosity": level,
                    }


def cases(part=None):
    for i, options in enumerate([{}, {"clusteredIndex": NAMED}]):
        for j, extra in enumerate([[], [{"key": {"n": -1}, "name": "byN"}]]):
            # Every schema owns its setup, collections and trial history.
            if part is not None and part != 2 * i + j:
                continue
            for size in [0, 17, 280]:
                name = f"t{i}_{j}_{size}"
                setup = list(prepare(name, options, size == 17, []))
                if size > 17:
                    docs = [{"_id": n, "n": size - n, "k": int(n % 11 != 0), "x": n % 2}
                            for n in range(size)]
                    setup.append({"insert": name, "documents": docs})
                setup.append({"createIndexes": name,
                              "indexes": [{"key": {"k": 1}, "name": "byK"}, *extra]})
                limits = [(0, 0), (0, 1), (0, 3), (2, 2)]
                if size > 17:
                    limits.extend([(0, 101), (0, 116), (103, 3)])
                for label, request in requests(name, "n" if extra else "_id", limits):
                    yield label, setup, request
                    setup = []


def capture(address, client, *, part=None):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(part), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_aggregate_sorts_cases(addresses, client, *, part=None):
    return compare_pipeline(addresses, client, lambda addr, factory: capture(addr, factory, part=part))
