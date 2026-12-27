"""Translate logical index specifications and inspect physical descriptors."""
from bson import Int64

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, STRICT, BUCKET, SIMPLE, WEAK
from timeseries_measurements_cases import reading

DB = "timeseries_indexes"
PARTIAL = "partialFilterExpression"
TTL = "expireAfterSeconds"


def spec(k, name="extra", **options):
    return {"key": k, "name": name, **options}


def create(name, *specs, **opts):
    return {"createIndexes": name, "indexes": list(specs), **opts}


def catalog(name, label):
    for target in [name, BUCKET + name]:
        for i, size in enumerate([101, 0, 1, 2]):
            cmd = {"listIndexes": target, "cursor": {"batchSize": size}, **(STRICT if i % 2 else {})}
            yield f"{label}-{target}-{size}", cmd, []
        for j, opts in enumerate([{"includeBuildUUIDs": True}, {"includeIndexBuildInfo": True}]):
            yield f"{label}-{target}-build-{j}", {"listIndexes": target, **opts}, []
        pipe = [{"$indexStats": {}}, {"$project": {"host": 0, "accesses": 0}}, {"$sort": {"name": 1}}]
        yield f"{label}-{target}-usage", aggregate(pipe, 1, target), []


def configurations():
    for key in [{"at": 1}, {"at": -1}, {"site": 1}, {"site.x": -1}, {"site": "hashed"},
                {"site.x": "hashed", "at": 1}, {"site": -1, "at": -1}, {"at": -1, "site": 1},
                {"n": 1}, {"n": -1}, {"site": 1, "v": -1, "at": 1}, {"i": -1, "n": 1},
                {"_id": 1}, {"_id": -1}, {"n.k": 1}, {"at.x": 1}, {"site_name": 1},
                {"control.min.v": 1}, {"meta": 1}, {"site": 1, "n": -1.0}, {"site.$**": 1},
                {"site": "2d"}, {"site": "2dsphere"}, {"site.x": "2dsphere", "at": 1}]:
        yield META, {}, spec(key)
    for key in [{"site": 1}, {"at": 1}, {"v": 1}]:
        for options in [{"background": True}, {"hidden": True, "background": False}, {"unique": False},
                        {"sparse": True}, {"v": 1}, {"prepareUnique": True},
                        {PARTIAL: {"site": "A"}}, {PARTIAL: {"site.z": {"$in": [4, 1, 2]}}},
                        {PARTIAL: {"site.x": {"$gt": 0, "$lt": 8}}},
                        {"collation": WEAK}]:
            if "v" in key and "sparse" in options:
                continue
            yield META, {}, spec(key, **options)
        for options in [{}, {"collation": SIMPLE}, {"collation": {"locale": "fr"}}]:
            yield META, {"collation": WEAK}, spec(key, **options)
    for key in [{"site": 1}, {"at": 1}, {"_id": -1}, {"z": Int64(1)}]:
        yield TIME, {}, {"name": "extra", "key": key}
    for order in [1, -1]:
        for opts in [{TTL: 900, PARTIAL: {"site": "limited"}},
                     {PARTIAL: {"site.x": {"$gt": 2}}, TTL: 3.5},
                     {PARTIAL: {"site": {"$exists": True}}, TTL: Int64(100), "hidden": True}]:
            yield META, {}, spec({"at": order}, **opts)


def change_cases(name, key, tag, api):
    for i, target in enumerate([{"name": "extra"}, {"keyPattern": key}]):
        for j, hidden in enumerate([True, True, False]):
            yield f"{tag}-hidden-{i}-{j}", [], {
                "collMod": name, "index": {**target, "hidden": hidden}, **api,
            }
    yield tag + "-again", [], create(name, spec(key), **api)
    yield tag + "-drop", [], {"dropIndexes": name, "index": key}
    yield tag + "-again-drop", [], {"dropIndexes": name, "index": "extra"}


def invalid():
    for series in [META, TIME]:
        for key in [{"at": "hashed"}, {"v": "hashed"}, {"v": "2d"}, {"n": "text"}, {"site": "text"},
                    {"at": "2dsphere"}, {"site": "hashed", "v": "hashed"}, {"n": "other"}]:
            yield series, spec(key)
        for key in [{"site": 1}, {"n": 1}, {"at": 1}, {"site": 1, "at": 1}, {"site": 1, "v": -1}]:
            for opts in [{"unique": True}, {TTL: 10}, {TTL: 10, PARTIAL: {"n": 1}},
                         {TTL: 10, PARTIAL: {"site": "a"}}]:
                if series == META and key == {"at": 1} and opts.get(PARTIAL) == {"site": "a"}:
                    continue
                yield series, spec(key, **opts)
        for key in [{"v": 1}, {"i": -1, "site": 1}]:
            for sparse in [True, False]:
                yield series, spec(key, sparse=sparse)
        for key in [{"v": 1}, {"_id": 1}, {"site": 1}]:
            yield series, spec(key, "_id_")
        for entry in [{}, {"key": {"v": 1}}, {"name": "x"}, spec("k"), spec({}), spec({"n": 0}),
                      spec({"site": 0}), spec({"n": 1}, 1), spec({"site": 1}, unsupported=True)]:
            yield series, entry


def lifecycle(address, client):
    records = []
    for i, (series, opts, entry) in enumerate(configurations()):
        name = f"meter{i}"
        api = STRICT if i % 3 == 0 else {}
        setup = [{"create": name, "timeseries": series, **opts}]
        records += capture_commands(address, client, DB, [
            (name + "-create", setup, create(name, entry, **api)),
            (name + "-duplicate", [], create(name, entry, **api)),
        ])
        records += capture_pipeline(address, client, DB, [], catalog(name, "initial"))
        if len(entry) == 2:
            records += capture_commands(address, client, DB, change_cases(name, entry["key"], name, api))
        else:
            records += capture_commands(address, client, DB, [
                (name + "-drop-by-name", [], {"dropIndexes": name, "index": "extra"}),
            ])
        records += capture_commands(address, client, DB, [
            (name + "-all", [], {"dropIndexes": name, "index": "*"}),
            (name + "-gone", [], {"drop": name}),
        ])
    return records


def writes():
    # With unordered inserts the first batch to fail is selected by bucket
    # opening order. A later row can belong to an earlier successful batch.
    for j, groups in enumerate(([0, 1, 0, 2, 1, 3], [0] * 6, [0, 1, 2, 1, 0, 3])):
        for ordered in [False, True]:
            name = f"mixed{j}_{int(ordered)}"
            setup = [{"create": name, "timeseries": META}, create(name, spec({"n": 1}))]
            docs = [reading(i, site=site, n=[0] if i == 2 else i) for i, site in enumerate(groups)]
            yield name + "-append", setup, {"insert": name, "documents": docs, "ordered": ordered}
            yield name + "-count", [], {"count": name}
            for i in range(len(groups)):
                yield f"{name}-row-{i}", [], {"count": name, "query": {"i": i}}
    for i, key in enumerate([{"n": 1}, {"n.x": -1}, {"n.0": 1}, {"site": 1, "n": -1}, {"site.k": 1}]):
        name = f"data{i}"
        setup = [{"create": name, "timeseries": META}, create(name, spec(key))]
        docs = [reading(j, site={"k": [j, j + 1]}, n=v) for j, v in enumerate([
            5, [1, 2], {"x": [1, 2]}, 80, "s", {"x": 3}, [], None,
        ])]
        yield name + "-insert", setup, {"insert": name, "documents": docs, "ordered": False}
        yield name + "-count", [], {"count": name}
        yield name + "-physical", [], {"count": BUCKET + name}
        yield name + "-hint", [], {"count": name, "hint": "extra"}
        yield name + "-drop", [], {"dropIndexes": name, "index": key}
        yield name + "-after", [], {"insert": name, "documents": docs}
        yield name + "-after-count", [], {"count": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = lifecycle(address, client)
            records += capture_commands(address, client, DB, (
                (f"error-{i}", [{"create": f"bad{i}", "timeseries": opts}], create(f"bad{i}", index))
                for i, (opts, index) in enumerate(invalid())
            ))
            records += capture_commands(address, client, DB, writes())
            return records
        finally:
            conn.drop_database(DB)


def timeseries_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
