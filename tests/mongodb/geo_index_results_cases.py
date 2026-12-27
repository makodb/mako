"""Verify row membership and cursor order over simple and compound distance keys."""
from aggregation_replay import capture_pipeline, compare_pipeline
from explain_geo_indexes_cases import sources
from geo_indexes_cases import create
from geo_near_cases import BASE, GLOBE, command
from near_find_cases import CENTER, MAX, NEAR, PICK, PLANE, SPHERE, SPHERICAL, near, documents

DB = "geo_index_results"


def collections():
    for name, rows, key, opts, filters in sources():
        if name.startswith("dense") and len(rows) != 602:
            continue
        yield name, rows, key, opts, filters
    for kind in [PLANE, SPHERE]:
        tags = [[1, 3], [0, 2], [1, 1], 5, 1, [], None]
        rows = [{**row, "tag": tags[i]} for i, row in enumerate(documents()[:len(tags)])]
        for direction in [-1, 1]:
            name = f"array_{kind}_{direction}"
            yield name, rows, {"loc": kind, "tag": direction}, {}, [
                {}, {"tag": 1}, {"tag": {"$lt": 3}}, {"tag": {"$gt": 0, "$lt": 2}},
                {"tag": {"$in": [1, 2]}}, {"tag": {"$in": [0, 1], "$gt": 0}},
                {"tag": None}, {"tag": [1, 3]}, {"tag": {"$exists": True}},
            ]


def reads(name, key, filters):
    sphere = key["loc"] == SPHERE
    anchor = CENTER if sphere else [0, 0]
    base = GLOBE if sphere else BASE
    params = [{"limit": 7}, {"limit": 1}, {"skip": 1, "limit": 3}]
    if not name.startswith("dense"):
        params.append({})
    for i, extra in enumerate(filters):
        for j, condition in enumerate([
            near(value=anchor), near(SPHERICAL), near(NEAR, anchor, (MAX, 170000 if sphere else 3)),
            near(SPHERICAL, [50, 30]), near(SPHERICAL, [.12, .21]),
        ]):
            for k, opts in enumerate(params):
                body = {"find": name, "filter": {**condition, **extra}, "batchSize": [0, 1, 2, 4][k],
                        "projection": PICK, **opts}
                yield f"{name}-{i}-{j}-{k}", body, []
        tail = [{"$limit": 9}, {"$project": PICK}]
        yield f"{name}-{i}-geo", command(name, {**base, "query": extra}, tail, batch=2), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            result = []
            for name, rows, key, opts, filters in collections():
                setup = [{"insert": name, "documents": rows}, create(name, key=key, **opts)]
                result.extend(capture_pipeline(address, client, DB, setup, reads(name, key, filters)))
            return result
        finally:
            conn.drop_database(DB)


def geo_index_results_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
