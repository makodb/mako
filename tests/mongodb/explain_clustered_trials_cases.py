"""Clustered identifier intervals compete with secondary index scans."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import BY_ID, BY_KEY, KEY, LIMIT, PROJECT, SKIP, SORT, aggregate
from explain_aggregate_pairs_cases import PRIMARY
from explain_groups_cases import normalize, KEYED, COUNT, GROUP
from explain_count_cases import INDEX, NAMED, prepare

DB = "explain_clustered_trials"


def cases():
    queries = PRIMARY + [
        {"_id": {"$gt": 2}, "k": 1}, {"_id": {"$gte": 0}, "k": 99},
        {"_id": {"$gt": 7}, "k": {"$gte": 1}}, {"_id": {"$lt": 10}, "k": 1},
        {"_id": {"$gte": 2, "$lte": 6}, "k": 2}, {"_id": {"$gte": 99}, "k": 1},
        {"_id": {"$lt": 0}, "k": 1}, {"_id": {"$gt": "A"}, "k": 1},
    ]
    for i, indexes in enumerate([[], [INDEX]]):
        name = f"keyed{i}"
        setup = list(prepare(name, {"clusteredIndex": NAMED}, True, indexes))
        for j, predicate in enumerate(queries):
            for k, order in enumerate([[], [BY_KEY], [SORT], [BY_ID]]):
                for t, tail in enumerate([
                    [], [LIMIT], [PROJECT], [KEY], [SKIP, LIMIT, PROJECT],
                    [COUNT], [GROUP], [KEYED], [{"$project": {"x": "$n"}}],
                ]):
                    body = aggregate(name, [{"$match": predicate}, *order, *tail])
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


def explain_clustered_trials_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
