"""Query predicates, field placement, projection syntax and indexed search."""

from . import fulltext_cases as fulltext, geo_cases as geo, geo_near_cases as distance
from .decimal128 import parse
from .operator_trials import Subject, population, reject
from .scripting import EXPRESSION
from .terms import Long, Regex


ROW = {"_id": 1, "v": 6, "s": "abc", "x": [1, 2, 3], "y": [1, 2], "games": [{"p": 1}, {"p": 4}]}


def field_tests():
    # A comparison can take a wide range of values. This case exercises
    # where the operator can appear, not which BSON types are permitted.
    for name, arg in (("$eq", 6), ("$ne", 5), ("$lt", 7), ("$lte", 6), ("$gt", 5), ("$gte", 6), ("$exists", True)):
        yield name, "root", {"v": {name: arg}}, {name: arg}, "limits.query_field", None
    for name, arg in (("$in", [6]), ("$nin", [7]), ("$all", [2])):
        field = "x" if name == "$all" else "v"
        yield name, "scalar", {field: {name: arg}}, {field: {name: arg[0]}}, "limits.query_list", None
    for label, value in (("negative", -1), ("null", None)):
        yield "$size", label, {"x": {"$size": 3}}, {"x": {"$size": value}}, "limits.query_size", None
    for label, value in (("short", [3]), ("long", [3, 0, 1]), ("type", 3), ("divisor", ["q", 0]),
                         ("remainder", [3, "r"]), ("null", [3, None])):
        yield "$mod", label, {"v": {"$mod": [3, 0]}}, {"v": {"$mod": value}}, "limits.query_mod", None
    for label, value in (("object", {"v": 1}), ("boolean", True), ("null", None), ("empty", []), ("unknown", 256)):
        yield "$type", label, {"v": {"$type": "int"}}, {"v": {"$type": value}}, "limits.query_type", None
    for name in ("$bitsAllClear", "$bitsAllSet", "$bitsAnyClear", "$bitsAnySet"):
        mask = 1 if name.endswith("Clear") else 2
        for label, bad in (
                ("mask", -1), ("position", [-1, 2]), ("fraction", 2.5), ("mask_boolean", True), ("null", None),
                ("object", {"value": 2}), ("string", "2"), ("nan", float("nan")), ("infinite", float("inf")),
                ("large", float(2**63)), ("decimal_fraction", parse("2.5")), ("decimal_large", parse("1e100")),
                ("mixed", [1, "1"]), ("flag", [False]), ("nested", [[1]]), ("empty_object", [{}]),
                ("fractional_position", [0, 2.5]), ("large_position", [Long(2**63 - 1)]),
                ("position_nan", [float("nan")]), ("position_huge", [1e100])):
            yield name, label, {"v": {name: mask}}, {"v": {name: bad}}, "bits.reject", None


def conditions():
    for name in ("$and", "$or", "$nor"):
        valid = {name: [{"v": 5 if name == "$nor" else 6}]}
        for label, arg in (("empty", []), ("type", "str"), ("member", ["str"])):
            yield name, label, valid, {name: arg}, "limits.query_logic", 2 if name == "$and" else None
    valid = {"v": {"$not": {"$lt": 5}}}
    for label, bad in (("root", {"$not": {"v": 1}}), ("text", {"v": {"$not": "x"}}), ("empty", {"v": {"$not": {}}})):
        yield "$not", label, valid, bad, "limits.query_not", 2
    pattern = {"s": {"$regex": "^a", "$options": "i"}}
    yield "$regex", "numeric", pattern, {"s": {"$regex": 123, "$options": "i"}}, "limits.query_regex", None
    for label, option in (("conflict", "m"), ("empty", "")):
        bad = {"s": {"$regex": Regex("^a", "i"), "$options": option}}
        yield "$options", label, pattern, bad, "limits.query_regex", None
    valid = {"$expr": {"$eq": ["$v", 6]}}
    nested = {"x": {"$elemMatch": valid}}
    yield "$expr", "element", valid, nested, "selector.element", None
    yield "$elemMatch", "expression", {"x": {"$elemMatch": {"$gt": 1}}}, nested, "selector.element", None
    schema = {"$jsonSchema": {"required": ["v"]}}
    yield "$jsonSchema", "duplicate", schema, {"$jsonSchema": {"required": ["v", "v"]}}, "schema.syntax", None
    yield "$jsonSchema", "unknown", schema, {"$jsonSchema": {"fake": True}}, "schema.unknown", None
    yield "$where", "type", {"$where": EXPRESSION}, {"$where": True}, "script.where_type", None


def projections():
    matches = {"x": {"$gt": 1}}
    for label, spec, code in (("exclude", {"x.$": 0}, 31395), ("repeat", {"x.$.p.$": 1}, 31394),
                              ("adjacent", {"x.$.$": 1}, 31394), ("unique", {"x.$": 1, "y.$": 1}, 31276)):
        yield "$", label, matches, {"x.$": 1}, spec, "limits.project_position", code
    for label, bad in (("empty", []), ("one", [1]), ("four", [1, 2, 3, 4]), ("text", "a"), ("object", {"k": 1})):
        yield "$slice", label, {}, {"x": {"$slice": [1, 1]}}, {"x": {"$slice": bad}}, "limits.project_slice", 28667
    element = {"games": {"$elemMatch": {"p": {"$gt": 1}}}}
    for kind, condition in (("text", {"$text": {"$search": "str"}}), ("where", {"$where": "this.a == this.b"}),
                            ("expression", {"$expr": 5})):
        yield "$elemMatch", kind, {}, element, {"games": {"$elemMatch": condition}}, "limits.project_element", 2


def geography():
    plane = geo.rows([(0, 0), (1, 1), (12, 12)])
    sphere = geo.rows([(0, 0), (1, 1), (12, 12)], True)
    for name, shape, bad in (("$box", [[-3, -3], [5, 5]], [[-3, -3]]),
                             ("$center", [[0, 0], 5.5], [[0, 0]]),
                             ("$centerSphere", [[0, 0], 0.1], [[0, 0]]),
                             ("$polygon", [[-2, -2], [10, -2], [-2, 10]], [[-2, -2], [10, -2]])):
        rows = sphere if name == "$centerSphere" else plane
        yield name, "short", rows, geo.within(name, shape), geo.within(name, bad), "limits.geometry"
    corners = geo.ring(-5, -5, 5, 5)
    polygon = geo.area("Polygon", [corners])
    yield "$geometry", "object", sphere, polygon, geo.within("$geometry", corners), "geo.region_syntax"
    for name in ("$geoWithin", "$geoIntersects"):
        flag = name == "$geoIntersects"
        valid = geo.area("Polygon", [corners], flag)
        bad = geo.area("Polygon", [corners[:-1]], flag)
        yield name, "closure", sphere, valid, bad, "geo.invalid_region"


def proximity():
    origin = geo.point(0, 0)
    line = {"type": "LineString", "coordinates": [[0, 0], [1, 1]]}
    for name in ("$near", "$nearSphere"):
        yield name, "point", distance.near(origin, name), distance.near(line, name), "near.point"
        for key, value in (("minDistance", 0), ("maxDistance", 500000)):
            valid = distance.near(origin, name, **{key: value})
            bad = distance.near(origin, name, **{key: -1})
            yield "$" + key, name[1:], valid, bad, "near.nonnegative"


def find(target, rows, valid, invalid, rule, code, *, driver, index=None, sorted_result=True):
    m = population(target, rows, driver=driver, index=index)
    options = {"sort": {"_id": 1}} if sorted_result else {}
    m.issue({"find": m.collection, **valid, **options})
    command = {"find": m.collection, **invalid, **options, "$db": m.database}
    return reject(m, target, command, (rule,), code)


def sphere_index(collection):
    return geo.index(collection, "2dsphere")


def cases(*, driver):
    for family in (field_tests, conditions):
        for name, label, valid, invalid, rule, code in family():
            yield find(Subject("query", name, label), [ROW], {"filter": valid}, {"filter": invalid}, rule, code,
                       driver=driver)
    for name, label, selector, valid, invalid, rule, code in projections():
        yield find(Subject("projection", name, label), [ROW], {"filter": selector, "projection": valid},
                   {"filter": selector, "projection": invalid}, rule, code, driver=driver)
    for name, label, rows, valid, invalid, rule in geography():
        yield find(Subject("query", name, label), rows, {"filter": valid}, {"filter": invalid}, rule, None,
                   driver=driver)
    for name, label, valid, invalid, rule in proximity():
        yield find(Subject("query", name, label), distance.earth(), {"filter": valid}, {"filter": invalid},
                   rule, None, driver=driver, index=sphere_index, sorted_result=False)
    text = fulltext.search("tea")
    yield find(Subject("query", "$text", "nor"), fulltext.data(), {"filter": text},
               {"filter": {"$nor": [text]}}, "fulltext.placement", None, driver=driver, index=fulltext.build)
