"""Distance ordering of distinct points in a single-index coordinate system."""

from math import hypot, inf, isfinite

from . import geo, query
from .expressions import ExpressionFailure, value
from .predicate import NUMBERS, predicate
from .terms import Distance, require


NEAR = {"$near", "$nearSphere"}


def applies(selector):
    return type(selector) is dict and any(type(v) is dict and NEAR.intersection(v) for v in selector.values())


def has_stage(stages):
    return any(type(s) is dict and ("$geoNear" in s or applies(s.get("$match"))) for s in stages)


def geokeys(indexes):
    require(indexes is not None, "known index state")
    return {k: kind for index in indexes.values() if not index.get("hidden")
            for k, kind in index["key"].items() if kind in ("2d", "2dsphere")}


def center(raw, spherical):
    if type(raw) is dict and raw.get("type") == "LineString":
        raise ExpressionFailure("near.point")
    return geo.point(raw, spherical)


def measure(a, b, unit):
    if unit == "grid":
        length = hypot(a[0] - b[0], a[1] - b[1])
        return Distance(length, length)
    if a == b:
        return Distance(0, 0)
    angle = geo.separation(a, b)
    require(angle > 1e-10, "well separated points")
    # A one-picoradian numerical allowance, then a half-unit in the
    # last place of the manual's equatorial radius (6378.1 km).
    low, high = angle - 1e-12, angle + 1e-12
    if unit == "radians":
        return Distance(low, high)
    require(unit == "meters", "declared distance unit")
    return Distance(low * 6_378_050, high * 6_378_150)


def ranked(rows, key, origin, unit, bounds, extra, rules):
    minimum, maximum = bounds.get("minDistance", 0), bounds.get("maxDistance", inf)
    for n in bounds.values():
        require(type(n) in NUMBERS and isfinite(n), "finite distance bound")
        if n < 0:
            raise ExpressionFailure("near.nonnegative")
    require(minimum <= maximum, "ordered distance bounds")
    match = predicate(extra, rules)
    selections = []
    for row in rows:
        if not match(row) or row.get(key) in (None, []):
            continue
        position = geo.point(row[key], unit != "grid")
        length = measure(origin, position, unit)
        if length.high < minimum or length.low > maximum:
            continue
        require(minimum <= length.low <= length.high <= maximum, "uncertain distance threshold")
        selections.append((length, row))
    selections.sort(key=lambda item: item[0].low)
    require(all(x[0].high < y[0].low for x, y in zip(selections, selections[1:])),
            "ambiguous distance order")
    return selections


def find(rows, indexes, request, rules):
    query.fields(request, ["find", "filter"], ["skip", "limit", "projection", "sort", "batchSize", "singleBatch"])
    selector = request["filter"]
    clauses = [(k, v) for k, v in selector.items() if type(v) is dict and NEAR.intersection(v)]
    require(len(clauses) == 1, "single proximity predicate")
    key, clause = clauses[0]
    query.simple(key)
    ops = NEAR.intersection(clause)
    require(len(ops) == 1, "one distance operator")
    op, = ops
    spec = clause[op]
    modern = type(spec) is dict
    if modern:
        query.fields(clause, [op])
        query.fields(spec, ["$geometry"], ["$minDistance", "$maxDistance"])
        raw = spec["$geometry"]
        require(type(raw) is dict, "GeoJSON geometry")
        bounds = {k[1:]: v for k, v in spec.items() if k != "$geometry"}
    else:
        query.fields(clause, [op], ["$minDistance", "$maxDistance"])
        raw = spec
        bounds = {k[1:]: v for k, v in clause.items() if k != op}
    unit = "meters" if modern else "radians" if op == "$nearSphere" else "grid"
    origin = center(raw, unit != "grid")
    kind = geokeys(indexes).get(key)
    if not kind or modern and kind != "2dsphere":
        raise ExpressionFailure("near.index")
    if unit == "grid":
        require(kind == "2d" and not bounds, "unbounded legacy near")
    if unit == "radians":
        require(kind == "2dsphere" or "minDistance" not in bounds, "minimum requires sphere index")
    rules.add("near.flat" if unit == "grid" else "near.sphere")
    if "sort" in request:
        rules.add("near.second_sort")
    if bounds:
        rules.add("near.bounds")
    extra = {k: v for k, v in selector.items() if k != key}
    ordered = ranked(rows, key, origin, unit, bounds, extra, rules)
    return query.select([row for _, row in ordered], {**request, "filter": {}}, rules, ordered=True)


def pipeline(rows, indexes, stages, rules):
    if any(applies(s.get("$match")) for s in stages if type(s) is dict):
        raise ExpressionFailure("near.embedded")
    if "$geoNear" not in stages[0] or any("$geoNear" in s for s in stages[1:]):
        raise ExpressionFailure("near.first")
    query.fields(stages[0], ["$geoNear"])
    spec = stages[0]["$geoNear"]
    query.fields(spec, ["near"], ["key", "distanceField", "includeLocs", "distanceMultiplier",
                                 "minDistance", "maxDistance", "query", "spherical"])
    keys = geokeys(indexes)
    if not keys:
        raise ExpressionFailure("near.index")
    if "key" in spec:
        key = query.simple(spec["key"])
        if key not in keys:
            raise ExpressionFailure("near.index")
    else:
        if list(keys.values()).count("2d") > 1 or list(keys.values()).count("2dsphere") > 1:
            raise ExpressionFailure("near.key")
        key = next((k for k, v in keys.items() if v == "2d"), next(iter(keys)))
    if "distanceField" not in spec:
        raise ExpressionFailure("near.field")
    field = query.simple(spec["distanceField"])
    location = query.simple(spec["includeLocs"]) if "includeLocs" in spec else None
    require(field != location and all(field not in row and location not in row for row in rows), "fresh fields")
    raw = spec["near"]
    spherical = spec.get("spherical", False)
    require(type(spherical) is bool, "boolean spherical")
    if type(raw) is dict:
        require(keys[key] == "2dsphere", "GeoJSON with sphere index")
        unit = "meters"
    else:
        unit = "radians" if spherical or keys[key] == "2dsphere" else "grid"
    origin = center(raw, unit != "grid")
    extra = spec.get("query", {})
    if applies(extra):
        raise ExpressionFailure("near.embedded")
    bounds = {k: value(spec[k], {}, rules) for k in ("minDistance", "maxDistance") if k in spec}
    require(all(type(n) in NUMBERS and n >= 0 for n in bounds.values()), "nonnegative stage distances")
    require(unit != "grid" or not bounds, "unbounded planar stage")
    scale = spec.get("distanceMultiplier", 1)
    require(type(scale) in NUMBERS and isfinite(scale) and 0 < scale <= 10_000_000, "positive scale")
    rules.add("near.stage")
    if bounds or location or extra or "distanceMultiplier" in spec:
        rules.add("near.output")
    result = []
    for d, row in ranked(rows, key, origin, unit, bounds, extra, rules):
        require(unit != "grid" or d.low.is_integer(), "exact integral grid distance")
        item = {**row, field: Distance(d.low * scale, d.high * scale)}
        if location:
            item[location] = row[key]
        result.append(item)
    return result
