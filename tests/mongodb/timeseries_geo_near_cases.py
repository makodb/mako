"""Distance ordering on measurements and indexed metadata in time series."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, STRICT
from timeseries_geo_indexes_cases import point, SPHERE, KEY, LINE, MULTI
from timeseries_indexes_cases import create, spec
from timeseries_measurements_cases import reading

DB = "timeseries_geo_near"
BASE = {"near": point(), "distanceField": "d", "key": "p", "spherical": True}
OP = "$geoNear"
REPORT = {"$replaceWith": {"i": "$i", "p": "$p",
                            "d": {"$round": ["$d", 7]}, "new": "$out", "loc": "$loc"}}


def inputs(n=14):
    points = [point(1, 1), point(3), [4, 2], None, "skip", point(), {}, [0.05, 0.3],
              point(0.4, 0.1), point(0, 2.5), [-0.3, 1], point(-15, 20), point(12, 8), point(2, 0.7)]
    return [reading(i, i, site={"pos": point((i % 3) + 1), "k": i % 3},
                    **({"p": p} if p != "skip" else {})) for i, p in enumerate(points[:n])]


def setup(name, series, indexes=(), docs=None):
    changes = [{"create": name, "timeseries": series},
               {"insert": name, "documents": inputs() if docs is None else docs}]
    if indexes:
        changes.append(create(name, *(spec(key, "geo" + str(j)) for j, key in enumerate(indexes))))
    return changes


def near(name, tag, options, *, head=(), tail=(REPORT,), batch=2, **kwargs):
    request = {k: v for k, v in {**BASE, **options}.items() if v is not None}
    pipeline = [*head, {OP: request}, *tail]
    return tag, {**aggregate(pipeline, batch, name), **kwargs}, []


def good(name):
    centers = [{}, {"spherical": False}, {"spherical": None}, {"near": [0, 0]},
               {"near": [0, 0], "spherical": False}, {"near": {"x": 0, "y": 0}, "spherical": None}]
    for i, center in enumerate(centers):
        for j, options in enumerate([
            {}, {"distanceMultiplier": 2}, {"minDistance": 0}, {"minDistance": 0.02},
            {"maxDistance": 0}, {"maxDistance": 3.1}, {"maxDistance": 400000},
            {"minDistance": 60000, "maxDistance": 310000}, {"maxDistance": 1, "minDistance": 5},
            {"distanceMultiplier": 0.25, "maxDistance": 4.0, "minDistance": 0.001},
            {"minDistance": {"$add": [0.1, 0.25]}}, {"maxDistance": {"$multiply": [3, 0.4]}},
            {"query": {}}, {"uniqueDocs": True}, {"distanceMultiplier": 10, "spherical": None},
        ]):
            tag = f"{name}-good-{i}-{j}"
            yield near(name, tag, {**center, **options}, batch=j % 4, **(STRICT if j % 2 else {}))
    for i, tail in enumerate([
        [{"$limit": 5}, REPORT], [{"$skip": 2}, {"$limit": 2}, REPORT],
        [{"$count": "n"}], [{"$match": {"i": {"$gt": 5}}}, REPORT],
        [{"$sort": {"i": 1}}, REPORT], [{"$group": {"_id": None, "rows": {"$push": "$i"}}}],
        [{"$project": {"_id": 0, "i": 1}}],
        [{"$project": {"_id": 0, "score": {"$meta": "geoNearDistance"}}}],
        [{"$project": {"_id": 0, "where": {"$meta": "geoNearPoint"}}}],
        [{"$facet": {"count": [{"$count": "n"}], "top": [{"$limit": 2}, REPORT]}}],
    ]):
        yield near(name, f"{name}-tail-{i}", {}, tail=tail)
    for i, hint in enumerate(["geo0", {"$natural": 1}, KEY, "absent"]):
        yield near(name, f"{name}-hint-{i}", {}, hint=hint)
    yield near(name, name + "-let", {"near": "$$p", "maxDistance": "$$max"},
               let={"p": {"$literal": point()}, "max": 400000})
    yield near(name, name + "-nested", {"distanceField": "out.distance"},
               tail=[{"$replaceWith": {"i": "$i", "scaled": {"$round": ["$out.distance", 6]}}}])
    yield near(name, name + "-scale", {"distanceMultiplier": 0}, tail=[{"$sort": {"i": 1}}, REPORT])
    yield near(name, name + "-query", {"near": point(0.1, -1.9)}, tail=[{"$limit": 3}, REPORT])
    yield near(name, name + "-missing", {"key": "not.here"})


def checks(name):
    for i, options in enumerate([
        {"key": None}, {"key": None, "query": {"i": 2}}, {"query": {"i": 2}},
        {"query": {"$and": [{}]}}, {"includeLocs": "pos"}, {"distanceField": None},
        {"query": {"p": 1}, "includeLocs": "x"}, {"key": ""}, {"key": "at"}, {"key": "site.pos"},
        {"near": None}, {"near": "$p"}, {"near": 1}, {"near": LINE}, {"near": [1]},
        {"near": point(200)}, {"near": MULTI}, {"near": "x"},
        {"minDistance": -1}, {"maxDistance": -1}, {"minDistance": "$i"},
        {"maxDistance": "$i"}, {"minDistance": "x"}, {"distanceMultiplier": -1},
        {"distanceMultiplier": "x"}, {"distanceField": 1}, {"near": [1, 2, 3, 4]},
    ]):
        yield near(name, f"{name}-opts-{i}", options)
    for i, head in enumerate([[{"$match": {"i": 1}}], [{"$match": {}}], [{"$project": {"p": 1}}],
                              [{"$limit": 4}], [{"$sort": {"i": -1}}], [{"$skip": 0}]]):
        yield near(name, f"{name}-order-{i}", {}, head=head)
    for i, key in enumerate(["site.pos", "p"]):
        for j, operator in enumerate(["$near", "$nearSphere"]):
            for k, val in enumerate([[0, 0], {"$geometry": point()}]):
                query = {key: {operator: val}}
                tag = f"{name}-near-{i}-{j}-{k}"
                yield tag, {"find": name, "filter": query, "projection": {"_id": 1}}, []
                yield tag + "-pipe", aggregate([{"$match": query}, REPORT], 1, name), []


def metadata(name):
    for j, opts in enumerate([{}, {"includeLocs": "loc"}, {"distanceField": "out.d"},
                              {"distanceField": "site.dist"}, {"distanceMultiplier": 2},
                              {"minDistance": 220000}, {"maxDistance": 134000},
                              {"near": [0, 0]}, {"query": {"site.k": 1}}, {"near": [2, 4], "spherical": False}]):
        for k, tail in enumerate([[REPORT], [{"$limit": 4}, REPORT], [{"$count": "n"}],
                                  [{"$project": {"i": 1, "_id": 0,
                                                 "meta": {"$meta": "geoNearDistance"}}}]]):
            yield near(name, f"{name}-meta-{j}-{k}", {"key": "site.pos", **opts}, tail=tail)


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, series in enumerate([META, TIME]):
                for j, indexes in enumerate([[], [KEY], [{"site.pos": SPHERE}]]):
                    if i and j == 2:
                        continue
                    name = f"meter{i}_{j}"
                    records += capture_pipeline(address, client, DB, setup(name, series, indexes), good(name))
                    records += capture_pipeline(address, client, DB, [], checks(name))
                    if not i:
                        records += capture_pipeline(address, client, DB, [], metadata(name))
            docs = [reading(i, i, p=p) for i, p in enumerate([
                point(2), [1, 1], LINE, MULTI, [2, 1, 1], 1, False, "text", {}, [point(1.7), point(2)],
                None, {"x": 1, "y": 3}, point(999),
            ])]
            cases = [near("mixed", f"mixed-{i}", changes) for i, changes in enumerate([
                {}, {"spherical": False, "near": [0, 0]}, {"near": [0, 0]}, {"maxDistance": 160000},
                {"minDistance": 150000}, {"maxDistance": 1e6, "distanceMultiplier": 0.1},
            ])]
            records += capture_pipeline(address, client, DB, setup("mixed", TIME, docs=docs), cases)
            return records
        finally:
            conn.drop_database(DB)


def timeseries_geo_near_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
