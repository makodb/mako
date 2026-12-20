"""Adaptive distance intervals, compound geo bounds and old spherical encodings."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_proximity_cases import normalize
from geo_indexes_cases import create
from near_find_cases import CENTER, MAX, NEAR, PLANE, SPHERE, SPHERICAL, documents, near

DB = "explain_geo_indexes"


def sources():
    for kind in [SPHERE, PLANE]:
        for size in [299, 300, 600, 601]:
            rows = [{"_id": i, "loc": [0, 0]} for i in range(size)]
            rows.append({"_id": size, "loc": [2, 3]})
            yield f"dense{kind}{size}", rows, {"loc": kind}, {}, [{}]
    for bits in [1, 3, 8, 12, 16, 32]:
        yield f"grid{bits}", documents(), {"loc": PLANE}, {"bits": bits}, [{}]
    for version in [1, 2, 3]:
        yield f"globe{version}", documents(True)[:8], {"loc": SPHERE}, {"2dsphereIndexVersion": version}, [{}]
    for i, key in enumerate([
        {"loc": SPHERE, "tag": 1}, {"tag": 1, "loc": SPHERE}, {"tag": -1, "loc": SPHERE},
        {"loc": PLANE, "tag": 1},
    ]):
        filters = [
            {}, {"tag": 0}, {"tag": 1}, {"tag": 4}, {"tag": {"$gt": 0}},
            {"tag": {"$lt": 1}}, {"tag": 1, "_id": 2}, {"tag": 1, "_id": {"$gt": 6}},
            {"tag": {"$in": [0, 1]}}, {"tag": {"$gt": 1}, "_id": {"$lt": 11}},
        ]
        yield f"compound{i}", documents(key["loc"] == SPHERE), key, {}, filters


def cases():
    for name, rows, key, options, filters in sources():
        setup = [{"insert": name, "documents": rows}, create(name, key=key, **options)]
        sphere = key["loc"] == SPHERE
        anchor = CENTER if sphere else [0, 0]
        conditions = [
            near(value=anchor), near(SPHERICAL), near(NEAR, anchor, (MAX, 170000 if sphere else 3)),
        ]
        for i, residual in enumerate(filters):
            for j, condition in enumerate(conditions):
                for k, (level, opts) in enumerate([
                    ("executionStats", {}), ("allPlansExecution", {"limit": 2}),
                    ("queryPlanner", {}),
                ]):
                    cmd = {"find": name, "filter": {**condition, **residual}, **opts}
                    yield f"{name}-{i}-{j}-{k}", setup, {"explain": cmd, "verbosity": level}
                    setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_geo_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
