"""Time-series index selection, grouped builds and visibility after DDL."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, STRICT, BUCKET
from timeseries_measurements_cases import reading
from timeseries_indexes_cases import spec, create, catalog, PARTIAL, TTL

DB = "timeseries_index_changes"


def changes(name, patterns):
    selectors = ["missing", "_id_", *[p["name"] for p in patterns],
                 {"missing": -1}, {"_id": 1}, *[p["key"] for p in patterns]]
    for i, key in enumerate(selectors):
        target = {"keyPattern": key} if isinstance(key, dict) else {"name": key}
        for j, options in enumerate([{"hidden": True}, {"hidden": True}, {"hidden": False},
                                     {"prepareUnique": True}, {"prepareUnique": False},
                                     {TTL: 88}, {"unique": True}, {"forceNonUnique": True}]):
            yield f"{name}-modify-{i}-{j}", [], {
                "collMod": name, "index": {**target, **options}, **(STRICT if j == 2 else {}),
            }
        for j, index in enumerate([{"hidden": True}, {TTL: 80}, {"prepareUnique": True}]):
            yield f"{name}-raw-{i}-{j}", [], {"collMod": BUCKET + name, "index": {**target, **index}}
    for i, key in enumerate(["missing", {"missing": 1}, "_id_", {"_id": 1}, {"at": 1}, {"n": 1},
                             {"n": "text"}, {"at": "hashed"}, {"n": "hashed"},
                             ["missing", "y"], ["x", "missing"], ["x", "z"], ["x"], ["y", "z"], "*"]):
        yield f"{name}-drop-{i}", [], {"dropIndexes": name, "index": key}
        yield f"{name}-restore-{i}", [], create(name, *patterns)


def groups():
    yield [spec({"n": 1}, "x"), spec({"site": -1}, "y"), spec({"at": -1}, "z")]
    yield [spec({"at": 1}, "x", **{PARTIAL: {"site": 2}, TTL: 600}),
           spec({"at": 1}, "y", **{PARTIAL: {"site": 3}, TTL: 900}),
           spec({"n": 1}, "z", **{PARTIAL: {"site": 1}})]
    yield [spec({"n": 1}, "x", **{PARTIAL: {"site": 1}}),
           spec({"n": 1}, "y", **{PARTIAL: {"site": 2}}), spec({"_id": 1}, "z")]
    yield [spec({"site": "hashed"}, "x"), spec({"n": -1, "site": 1}, "y"),
           spec({"site": -1, "at": 1}, "z")]


def reads(name, specs):
    # Projection and explicit order keep the comparison independent of the physical order of columns.
    query = {"n": {"$gte": 1}}
    for i, hint in enumerate([p["name"] for p in specs] + [p["key"] for p in specs]):
        find = {"find": name, "filter": query, "projection": {"_id": 1}, "hint": hint,
                "sort": {"i": 1}, "batchSize": 1}
        yield f"{name}-find-{i}", find, []
        yield f"{name}-aggregate-{i}", {
            "aggregate": name, "hint": hint, "cursor": {"batchSize": 1},
            "pipeline": [{"$match": query}, {"$sort": {"i": 1}}, {"$project": {"_id": 1}}],
        }, []


def builds():
    one = spec({"n": 1}, "x")
    for i, group in enumerate([
        [one, spec({"n": -1}, "x")], [one, spec({"n": 1}, "y")], [one, spec({"at": "hashed"}, "y")],
        [one, spec({"at": -1}, "y", unique=True)], [one, spec({"site": "text"}, "y")],
        [one, spec({"site": 1, "at": 1}, "y")], [one, spec({"n": "hashed"}, "y")],
        [spec({"site": -1}, "z"), spec({"at": 1}, "w", **{TTL: 4})],
    ]):
        name = f"build{i}"
        setup = [{"create": name, "timeseries": META}]
        if i < 2:
            setup.append(create(name, one))
        yield name + "-group", setup, create(name, *group)
        yield name + "-last", [], create(name, one)


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, patterns in enumerate(groups()):
                name = f"meter{i}"
                docs = [reading(j, 500_000_000, site=j % 4, n=j) for j in range(8)]
                setup = [{"create": name, "timeseries": META}, {"insert": name, "documents": docs}]
                records += capture_commands(address, client, DB, [
                    (name + "-new", setup, create(name, *patterns)),
                    (name + "-again", [], create(name, *patterns)),
                ])
                records += capture_pipeline(address, client, DB, [], catalog(name, "start"))
                records += capture_pipeline(address, client, DB, [], reads(name, patterns))
                records += capture_commands(address, client, DB, changes(name, patterns))
                records += capture_pipeline(address, client, DB, [], catalog(name, "end"))
            records += capture_commands(address, client, DB, builds())
            return records
        finally:
            conn.drop_database(DB)


def timeseries_index_changes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
