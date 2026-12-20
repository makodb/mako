"""Geospatial indexes on compressed measurement columns."""
from bson import Int64

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, BUCKET, SIMPLE, WEAK, STRICT
from timeseries_deletes_cases import delete, entry
from timeseries_indexes_cases import catalog, create, spec
from timeseries_measurements_cases import reading
from validate_cases import normalize

DB = "timeseries_geo_indexes"
SPHERE = "2dsphere"
V = "2dsphereIndexVersion"
KEY = {"p": SPHERE}
LINE = {"type": "LineString", "coordinates": [[0, 0], [1, 2]]}
MULTI = {"type": "MultiPoint", "coordinates": [[1, 0], [2, 3]]}


def point(x=0, y=0):
    return {"type": "Point", "coordinates": [x, y]}


def readings(values, offset=0):
    return [reading(i, i, n=i, **({"p": p} if p != "missing" else {}))
            for i, p in enumerate(values, offset)]


def definitions():
    for series in [META, TIME]:
        for key in [KEY, {"p.loc": SPHERE}, {"n": -1, **KEY}, {**KEY, "at": -1},
                    {"site.v": 1, "n": -1, **KEY}, {**KEY, "q": SPHERE}, {"_id": SPHERE}]:
            yield series, key, {}
    for opts in [{V: 3.0}, {V: Int64(3)}, {V: 3, "hidden": True, "background": True},
                 {"partialFilterExpression": {"site": 2}}, {"partialFilterExpression": {"i": {"$gt": 1}}},
                 {"collation": SIMPLE}, {"hidden": True}]:
        yield META, KEY, opts


def invalid():
    for version in [0, 1, 2, -1, 4, 2.9, "3", None, [], {}]:
        yield KEY, {V: version}
    for key in [{"p": "2dsphere_bucket"}, {"p": "2d"}, {"site": SPHERE, **KEY},
                {**KEY, "site.k": "hashed"}, {**KEY, "site": "2d"}, {"at": SPHERE}]:
        yield key, {}
    for opts in [{"unique": True}, {"sparse": False}, {"collation": WEAK},
                 {"expireAfterSeconds": 50}, {"expireAfterSeconds": 30, "partialFilterExpression": {"site": 2}}]:
        yield KEY, opts


def indexed():
    for size in [1, 2, 5, 20, 21, 100, 150]:
        yield KEY, [point(i) for i in range(size)]
    for values in [[point(1)] * 8, [point(i % 3, i % 5) for i in range(50)],
                   [point(i / 1_000_000) for i in range(200)],
                   [point(179, 60), point(-179, 60), point(180, 89)],
                   [[i, 2] for i in range(7)], [{"x": i, "y": 0} for i in range(6)],
                   [point(), None, {}, "missing", point(1), [2, 3], [], [4, 5]],
                   [None, {}, "missing", []], ["missing", "missing", point(1), "missing"]]:
        yield KEY, values
    for key in [{"p.loc": SPHERE}, {"p.loc": SPHERE, "n": 1}]:
        yield key, [{"loc": point(i)} for i in range(11)]
    yield {"p.loc": SPHERE}, [[{"loc": point(i)} for i in range(7)], [{"loc": [1, 2]}], "missing"]
    for key in [{**KEY, "n": -1}, {"i": 1, **KEY}, {**KEY, "q": SPHERE}]:
        yield key, [point(i, 1) for i in range(25)]


def malformed():
    for p in [1, "bad", False, [1], [0, "y"], [180, 91], [-181, 30], point(4, 101),
              {"type": "Point"}, {"type": "bogus", "coordinates": [1, 2]},
              [point(1), point(2)], {"a": []}, LINE, MULTI]:
        yield KEY, [p]
    yield {"p.loc": SPHERE}, [{"loc": 5}]
    yield {"p.loc": SPHERE}, [[{"loc": 5}]]
    for p in [1, LINE, MULTI, point(190), [1, 100]]:
        before = [1, 2] if isinstance(p, list) else point(1)
        yield KEY, [before, p, before]


def validate(name):
    return {"validate": BUCKET + name, "full": True}


def inspect(name, tag):
    pipe = [{"$replaceWith": {"_id": "$_id", "i": "$i"}}, {"$sort": {"i": 1}}]
    for j, extra in enumerate([{}, {"hint": "extra"}, {"hint": "extra", "allowDiskUse": True}]):
        yield f"{tag}-seen-{j}", {**aggregate(pipe, 2, name), **extra}, []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, (series, key, options) in enumerate(definitions()):
                tag = f"d{i}"
                start = [{"create": tag, "timeseries": series}]
                cmd = create(tag, spec(key, **options), **(STRICT if i % 2 else {}))
                records += capture_commands(address, client, DB, [(tag, start, cmd), (tag + "-twice", [], cmd)])
                records += capture_pipeline(address, client, DB, [], catalog(tag, tag))
                records += capture_commands(address, client, DB, [
                    (tag + "-hide", [], {"collMod": tag, "index": {"keyPattern": key, "hidden": True}}),
                    (tag + "-show", [], {"collMod": tag, "index": {"name": "extra", "hidden": False}}),
                    (tag + "-drop", [], {"dropIndexes": tag, "index": key}),
                ])
            for i, (key, opts) in enumerate(invalid()):
                records += capture_commands(address, client, DB, [(f"bad{i}",
                    [{"create": "bad", "timeseries": META}] if i == 0 else [], create("bad", spec(key, **opts)))])
            for j, cases in enumerate([indexed, malformed]):
                for i, (key, values) in enumerate(cases()):
                    for reverse in [False, True]:
                        name = f"g{j}_{i}_{int(reverse)}"
                        start = [{"create": name, "timeseries": TIME}]
                        add = {"insert": name, "documents": readings(values), "ordered": not reverse}
                        build = create(name, spec(key))
                        steps = [(name + "-create", start, build), (name + "-data", [], add)]
                        if not j and reverse:
                            steps = [(name + "-data", start, add), (name + "-create", [], build)]
                        records += capture_commands(address, client, DB, steps)
                        records += capture_commands(address, client, DB, [
                            (name + "-valid", [], validate(name))], normalize=normalize)
                        records += capture_pipeline(address, client, DB, [], inspect(name, name))
                        if not j:
                            records += capture_commands(address, client, DB, [
                                (name + "-remove", [], delete(name, entry({"i": {"$mod": [2, 1]}})))])
                            records += capture_commands(address, client, DB, [
                                (name + "-after", [], validate(name))], normalize=normalize)
                            records += capture_pipeline(address, client, DB, [], inspect(name, name + "-after"))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_geo_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
