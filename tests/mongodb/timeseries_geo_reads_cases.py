"""Indexed time-series regions, metadata pushdown, hints and row removal."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, BUCKET, STRICT
from timeseries_deletes_cases import delete, entry, fm
from timeseries_geo_indexes_cases import KEY, SPHERE, point
from timeseries_geo_near_cases import inputs, setup, near
from validate_cases import normalize

DB = "timeseries_geo_reads"
SITE = {"site.pos": SPHERE}
SPHERICAL = {"$geoWithin": {"$centerSphere": [[0, 0], 0.046]}}
PLANAR = {"$geoWithin": {"$box": [[0, 0], [2, 2]]}}
POLYGON = {"$geometry": {"type": "Polygon",
                         "coordinates": [[[-1, -2], [4, -2], [4, 3], [-1, 3], [-1, -2]]]}}
IDENTITY = {"$replaceWith": {"_id": "$_id"}}


def queries():
    for region in [SPHERICAL, PLANAR, {"$within": {"$center": [[0, 0], 5]}},
                   {"$geoWithin": POLYGON}, {"$geoIntersects": POLYGON},
                   {"$geoIntersects": {"$geometry": point(1, 1)}}]:
        yield {"p": region}
    yield {"site.pos": SPHERICAL}
    yield {"site.k": 1, "p": SPHERICAL}
    yield {"site.k": 0, "i": {"$gt": 0}, "p": SPHERICAL}
    yield {"$or": [{"p": SPHERICAL}, {"i": 4}]}
    yield {"p": {"$not": SPHERICAL}}
    yield {"missing.p": SPHERICAL}
    yield {"p": {"$near": [0, 0]}}
    yield {"p": {"$nearSphere": {"$geometry": point()}}}


def reads(name):
    for j, query in enumerate(queries()):
        for k, options in enumerate([{}, {"hint": "geo0"}, {"hint": KEY},
                                     {"hint": "bad"}, {"hint": {"$natural": -1}}]):
            key = f"{name}-q{j}h{k}"
            api = STRICT if (j + k) % 2 else {}
            yield key, {"find": name, "filter": query, "projection": {"_id": 1},
                        "batchSize": 3, **options, **api}, []
            stages = [{"$match": query}, {"$sort": {"_id": 1}}, IDENTITY]
            yield key + "-agg", {**aggregate(stages, k, name), **options, **api}, []
    for i, match in enumerate([{"site.k": 1}, {"site.k": {"$gte": 1}}, {"site": {"$exists": True}},
                               {"site.k": 1, "i": 4}, {"i": {"$exists": True}}, {"site.pos": SPHERICAL}]):
        for j, opts in enumerate([{}, {"key": "site.pos"}, {"minDistance": 10000}]):
            yield near(name, f"{name}-pre{i}-{j}", opts, head=[{"$match": match}])
    for i, options in enumerate([{"minDistance": 10000}, {"near": [1, 0], "minDistance": 0.05},
                                 {"near": [-1, 2], "minDistance": 0.5, "maxDistance": 0.3},
                                 {"near": [0, 0], "spherical": False, "minDistance": 0.5},
                                 {"near": point(10, 30), "minDistance": 1e9}]):
        yield near(name, f"{name}-inner{i}", options, hint="missing")


def counts(name):
    for j, query in enumerate(queries()):
        for k, options in enumerate([{}, {"hint": KEY}, {"hint": "absent"}]):
            yield f"{name}-count{j}h{k}", [], {"count": name, "query": query, **options}


def writes(name):
    for j, query in enumerate(list(queries())[:11]):
        for k, opts in enumerate([{}, {"hint": "absent"}, {"hint": "geo0"}]):
            key = f"{name}-write{j}h{k}"
            reset = [delete(name, entry()), {"insert": name, "documents": inputs()}]
            yield key + "-fm", reset, fm(name, query, **opts)
            yield key + "-one", [], delete(name, entry(query, 1, **opts))
            yield key + "-many", [], delete(name, entry(query, 0, **opts))
            yield key + "-remaining", [], {"count": name, "query": query}
            yield key + "-validate", [], {"validate": BUCKET + name, "full": True}


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, series in enumerate([META, TIME]):
                for j, indexes in enumerate([[], [KEY], [SITE, KEY]]):
                    if i and j == 2:
                        continue
                    name = f"region{i}_{j}"
                    records += capture_pipeline(address, client, DB, setup(name, series, indexes), reads(name))
                    records += capture_commands(address, client, DB, counts(name))
                    records += capture_commands(address, client, DB, writes(name), normalize)
                    records += capture_pipeline(address, client, DB, [], [
                        (name + "-remaining", aggregate([{"$sort": {"_id": 1}}, IDENTITY], 1, name), []),
                    ])
            return records
        finally:
            conn.drop_database(DB)


def timeseries_geo_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
