"""Classic find plans, scores, rejected scans and intersections on two indexes."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_pairs_cases import BY_N, PRIMARY, SECONDARY
from explain_count_cases import INDEX, NAMED, prepare
from text_explain_cases import normalize

DB = "explain_find_trials"


def cases():
    for i, (schema, indexes, queries) in enumerate([
        ({}, [INDEX], PRIMARY), ({"clusteredIndex": NAMED}, [INDEX], PRIMARY),
        ({}, [INDEX, BY_N], SECONDARY), ({}, [BY_N, INDEX], SECONDARY),
    ]):
        name = f"pair{i}"
        setup = list(prepare(name, schema, True, indexes))
        for j, query in enumerate(queries):
            for k, order in enumerate([{}, {"k": 1}, {"n": -1}, {"_id": -1} if i < 2 else {"x": 1}]):
                for t, opts in enumerate([
                    {}, {"limit": 2}, {"skip": 1, "limit": 2},
                    {"projection": {"n": 1}}, {"projection": {"n": 1}, "limit": 2},
                    {"skip": 1, "limit": 2, "projection": {"k": 1, "_id": 0}},
                    {"projection": {"_id": 1}}, {"projection": {"k": 1, "_id": 0}},
                    {"projection": {"x": "$n"}}, {"projection": {"n": 0}},
                ]):
                    body = {"find": name, "filter": query, **opts}
                    if order:
                        body["sort"] = order
                    for level in ["queryPlanner", "allPlansExecution"]:
                        yield f"{name}-{j}-{k}-{t}-{level}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_find_trials_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
