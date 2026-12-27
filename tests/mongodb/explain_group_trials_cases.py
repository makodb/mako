"""Classic index trials can feed a group in the query executor."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import BY_KEY, KEY, LIMIT, PROJECT, SKIP, SORT, aggregate
from explain_aggregate_pairs_cases import PRIMARY, SECONDARY, BY_N
from explain_groups_cases import normalize, GLOBAL, KEYED, COUNTS, ARRAY, AVG, COUNT, GROUP
from explain_count_cases import INDEX, prepare

DB = "explain_group_trials"


def cases():
    for i, (indexes, queries) in enumerate([
        ([INDEX], PRIMARY), ([INDEX, BY_N], SECONDARY), ([BY_N, INDEX], SECONDARY),
    ]):
        name = f"pair{i}"
        setup = list(prepare(name, {}, True, indexes))
        for j, predicate in enumerate(queries):
            for k, prefix in enumerate([[], [BY_KEY], [SORT]]):
                for t, tail in enumerate([
                    [GROUP], [COUNT], [GLOBAL], [COUNTS], [KEYED], [AVG], [ARRAY],
                    [PROJECT, COUNT], [KEY, KEYED], [LIMIT, COUNT], [SKIP, LIMIT, GROUP],
                    [GROUP, LIMIT], [GROUP, GLOBAL], [KEYED, SORT, LIMIT],
                ]):
                    body = aggregate(name, [{"$match": predicate}, *prefix, *tail])
                    for level in ["allPlansExecution", "executionStats" if j % 2 else "queryPlanner"]:
                        yield f"{name}-{j}-{k}-{t}-{level}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_group_trials_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
