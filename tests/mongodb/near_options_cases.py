"""Compound and multikey proximity indexes, metadata and nested pipelines."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from geo_indexes_cases import PLANE, SPHERE, create
from geo_near_cases import BASE, GEO, GLOBE, LIMIT, MATCH, command
from geo_predicates_cases import CORNER, INNER, ORIGIN, OUTER, point
from near_find_cases import ANCHOR, CENTER, DISTANCE, LOCATION, MAX, META, MIN, NEAR, PICK, SPHERICAL, near

DB = "geo_near_options"
FIND = {"_id": 1, "tag": 1, "d": DISTANCE, "p": LOCATION}
STAGE = {"$project": {"_id": 1, "tag": 1, "d": 1, "p": 1}}
PARTIAL = {"partialFilterExpression": {"tag": 1}}


def sources():
    for kind in [PLANE, SPHERE]:
        for label, opts in [
            ("basic", {}), ("partial", PARTIAL), ("hidden", {"hidden": True}), ("sparse", {"sparse": True}),
            ("combined", {"key": {"loc": kind, "tag": 1}}), ("deep", {"key": {"array.loc": kind}}),
        ]:
            yield f"{label}_{kind}", kind, opts
    yield "prefix", SPHERE, {"key": {"tag": -1, "loc": SPHERE}}
    yield "many", SPHERE, {"key": {"loc": SPHERE, "alt": SPHERE}}
    yield "legacy", SPHERE, {"2dsphereIndexVersion": 2}
    yield "low", PLANE, {"bits": 6, "min": -200, "max": 200}


def setup():
    yield "clear", [], {"dropDatabase": 1}
    for name, kind, opts in sources():
        rows = []
        for i, loc in enumerate([INNER, CORNER, OUTER, ORIGIN, [-178, 1], [178, -2], [-2, 6], [80, 89]]):
            second = [20 + i, 30 - i]
            rows.append({"_id": i, "tag": i % 2, "loc": loc, "array": [{"loc": second}, {"loc": loc}], "alt": second})
        yield f"seed-{name}", [], {"insert": name, "documents": rows}
        yield f"index-{name}", [], create(name, kind, **opts)
    for kind in [PLANE, SPHERE]:
        name = f"multiple_{kind}"
        values = [[ORIGIN, OUTER], [CORNER, INNER], [OUTER, [10, 10]], [[10, -1], [.5, .25]], [7, 9]]
        if kind == SPHERE:
            values = [{"type": "MultiPoint", "coordinates": v} for v in values[:-1]] + [point(values[-1])]
        yield f"seed-{name}", [], {"insert": name, "documents": [
            {"_id": i, "tag": i % 2, "loc": v} for i, v in enumerate(values)]}
        yield f"index-{name}", [], create(name, kind)
    yield "anchors", [], {"insert": "anchors", "documents": [
        {"_id": 1, "point": ANCHOR, "loc": ORIGIN, "tag": 0},
        {"_id": 2, "point": point(CORNER), "loc": CORNER, "tag": 1},
    ]}


def plans():
    for name, kind, opts in sources():
        field = "array.loc" if name.startswith("deep") else "loc"
        base = BASE if kind == PLANE else GLOBE
        center = ORIGIN if kind == PLANE else CENTER
        for i, extra in enumerate([{}, {"tag": 1}, {"tag": 0}, {"tag": {"$gte": 1}}]):
            for j, options in enumerate([{}, {"hint": "g"}, {"apiVersion": "1", "apiStrict": True}]):
                query = {field: {NEAR: center}, **extra}
                yield f"query-{name}-{i}-{j}", {"find": name, "filter": query, "projection": FIND,
                                                 "batchSize": 2, **options}, []
                params = {**base, "query": extra, "includeLocs": "p"}
                if j:
                    params["key"] = field
                yield f"stage-{name}-{i}-{j}", command(name, params, [STAGE], batch=1, **options), []
        for k, key in enumerate(["loc", "alt", "array.loc"]):
            yield f"field-{name}-{k}", command(name, {**base, "key": key}, [LIMIT, STAGE]), []
    for kind in [PLANE, SPHERE]:
        for dataset in ["multiple", "basic"]:
            name = f"{dataset}_{kind}"
            for i, (a, b) in enumerate([(0, 0), (0, 1), (.01, 2), (1, 5), (0, 180),
                                         (1, 1000000), (100000, 300000), (21000000, 25000000)]):
                for j, (op, center, opts) in enumerate([
                    (NEAR, ORIGIN if kind == PLANE else ANCHOR, BASE if kind == PLANE else GLOBE),
                    (SPHERICAL, ORIGIN, {**BASE, "spherical": True})
                ]):
                    q = near(op, center, (MIN, a), (MAX, b))
                    yield f"range-{name}-{i}-{j}", {"find": name, "filter": q, "projection": FIND}, []
                    yield f"range-stage-{name}-{i}-{j}", command(name, {
                        **opts, "minDistance": a, "maxDistance": b, "includeLocs": "p"
                    }, [STAGE]), []


def metadata():
    for kind in [PLANE, SPHERE]:
        name = f"multiple_{kind}"
        base = BASE if kind == PLANE else GLOBE
        q = near(NEAR, ORIGIN if kind == PLANE else CENTER)
        for i, key in enumerate([{"k": DISTANCE}, {"k": LOCATION}, {"tag": 1, "t": DISTANCE},
                                 {"k": DISTANCE, "_id": -1}, {"a": DISTANCE, "b": DISTANCE}]):
            yield f"sort-find-{kind}-{i}", {"find": name, "filter": q, "sort": key, "projection": META}, []
            yield f"sort-stage-{kind}-{i}", command(name, base, [{"$sort": key}, {"$project": META}]), []
        for i, step in enumerate([
            {"$sort": {"tag": -1, "_id": 1}},
            {"$replaceWith": {"_id": "$_id", "tag": "$tag"}},
            {"$unset": ["d", "loc"]},
            {"$project": PICK},
            {"$unwind": "$loc"},
            {"$group": {"_id": "$tag", "n": {"$sum": 1}}},
            {"$redact": "$$KEEP"},
            {"$setWindowFields": {"sortBy": PICK, "output": {"row": {"$documentNumber": {}}}}},
            {"$limit": 4},
            {"$set": {"loc": 5}},
        ]):
            yield f"downstream-{kind}-{i}", command(name, base, [step, {"$project": META}, {"$sort": PICK}]), []
        for i, prefix in enumerate([[], [{"$set": {"saved": LOCATION}}], [{"$set": {"saved": DISTANCE}}]]):
            for j, extra in enumerate([{}, {"includeLocs": "reported"}]):
                for k, action in enumerate(["$$KEEP", "$$DESCEND"]):
                    yield f"redact-{kind}-{i}-{j}-{k}", command(name, {**base, **extra}, [
                        *prefix, {"$redact": action}, {"$project": {**META, "saved": 1}},
                    ]), []
        for i, extra in enumerate([{"maxDistance": {"$add": [2, 3]}}, {"minDistance": {"$const": 1}},
                                   {"query": {"$expr": {"$eq": ["$tag", "$$selected"]}}},
                                   {"query": {"tag": 1}}, {"includeLocs": "selected.loc", "distanceField": "selected.d"}]):
            yield f"filtered-{kind}-{i}", command(name, {**base, **extra}, [LIMIT], let={"selected": 1}), []


def subpipelines():
    for name, base, variable in [("basic_2d", BASE, "$loc"), ("basic_2dsphere", GLOBE, "$point")]:
        for i, (start, tail) in enumerate([
            (base, [LIMIT, STAGE]), (base, [MATCH, LIMIT, STAGE]),
            ({**base, "near": "$$pt"}, [LIMIT, STAGE]),
            ({**base, "near": "$$pt", "query": {"$expr": {"$eq": ["$tag", "$$tag"]}}}, [LIMIT, STAGE]),
            (base, [LIMIT, {"$project": META}]),
        ]):
            stages = [{GEO: start}, *tail]
            lookup = {"from": name, "let": {"pt": variable, "tag": "$tag"}, "pipeline": stages, "as": "nearby"}
            for j, spec in enumerate([lookup, {**lookup, "localField": "tag", "foreignField": "tag"}]):
                yield f"lookup-{name}-{i}-{j}", aggregate([{"$lookup": spec}], 1, "anchors"), []
            if i not in (2, 3):
                union = {"$unionWith": {"coll": name, "pipeline": stages}}
                yield f"union-{name}-{i}", aggregate([union], 1, "anchors"), []
                yield f"facet-union-{name}-{i}", aggregate([{"$facet": {"results": [union]}}], 1, "anchors"), []
                yield f"facet-{name}-{i}", aggregate([{"$facet": {"results": stages}}], 1, name), []
        for i, tail in enumerate([[{"$out": "out"}], [{"$merge": "out"}]]):
            yield f"sink-{name}-{i}", command(name, base, [LIMIT, STAGE, *tail]), []
            yield f"read-{name}-{i}", {"find": "out", "sort": PICK}, []


def capture(address, client):
    return (capture_commands(address, client, DB, setup())
            + capture_pipeline(address, client, DB, [], plans())
            + capture_pipeline(address, client, DB, [], metadata())
            + capture_pipeline(address, client, DB, [], subpipelines()))


def near_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
