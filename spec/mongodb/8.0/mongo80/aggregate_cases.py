"""Standalone read-only pipeline witnesses and state preservation checks."""

from .model import Model
from .terms import Long


def run(name, documents, pipelines):
    m = Model("aggregate-" + name, "agg_" + name)
    c = m.collection
    m.issue({"insert": c, "documents": documents}, sequence="documents")
    for stages in pipelines:
        m.issue({"aggregate": c, "pipeline": stages, "cursor": {}})
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def histories():
    rows = [
        {"_id": 1, "key": 1, "v": 8, "meta": {"region": "east"}},
        {"_id": 2, "key": 2, "v": 3, "meta": {"region": "west"}},
        {"_id": 3, "key": 1, "v": 8, "meta": {"region": "east"}},
        {"_id": 4, "key": 3, "v": 4, "meta": {"region": "east"}},
        {"_id": 5, "key": 2, "v": -1, "meta": {"region": "east"}},
        {"_id": 6, "key": 1, "v": 5, "meta": {"region": "east"}},
    ]
    measures = {"cardinality": {"$count": {}}, "n": {"$sum": 1},
                "lo": {"$min": "$v"}, "hi": {"$max": "$v"},
                "sum": {"$sum": "$v"}, "mean": {"$avg": "$v"}}
    options = Model("aggregate-options", "agg_options")
    c = options.collection
    options.issue({"insert": c, "documents": rows})
    for disk, hint in ((True, "_id_"), (False, {"_id": 1})):
        handle = options.issue({"aggregate": c, "allowDiskUse": disk, "hint": hint,
                                "comment": {"option": disk}, "maxTimeMS": 0,
                                "pipeline": [{"$sort": {"_id": 1}}], "cursor": {"batchSize": 2}})
        options.issue({"getMore": handle, "collection": c})
    options.issue({"find": c, "sort": {"_id": 1}})
    yield options.finish()

    yield run("totals", rows, [
        [{"$group": {"_id": "$key", **measures}}],
        [{"$group": {"_id": "$meta.region", **measures}}],
        [{"$group": {"_id": None, **measures}}],
        [{"$group": {"_id": "$key", **measures}}, {"$sort": {"sum": -1, "_id": 1}},
         {"$skip": 1}, {"$limit": 1}],
        [{"$sortByCount": "$key"}],
        [{"$match": {"key": 4}}, {"$count": "n"}],
        [{"$match": {"key": 1}}, {"$count": "n"}],
    ])
    grouped = {"$group": {"_id": "$key", "start": {"$first": "$v"}, "end": {"$last": "$v"},
                           "all": {"$push": "$v"}, "unique": {"$addToSet": "$v"},
                           "initial": {"$firstN": {"n": 2, "input": "$_id"}},
                           "final": {"$lastN": {"n": 2, "input": "$_id"}}}}
    yield run("sequence", rows, [
        [{"$sort": {"_id": direction}}, grouped, {"$sort": {"_id": 1}}] for direction in (1, -1)
    ])
    yield run("nulls", [{"_id": 1}, {"_id": 2, "v": None}, {"_id": 3, "v": 7}, {"_id": 4}], [
        [{"$sort": {"_id": 1}}, {"$group": {"_id": None, **measures, "first": {"$first": "$v"},
         "last": {"$last": "$v"}, "a": {"$firstN": {"n": 3, "input": "$v"}},
         "b": {"$lastN": {"n": 3, "input": "$v"}}}}],
        [{"$match": {"v": None}}, {"$group": {"_id": None, **measures}}],
    ])
    yield run("numeric", [
        {"_id": 1, "v": 2, "big": 2**31 - 1, "mixed": Long(2)},
        {"_id": 2, "v": "missing", "big": 1, "mixed": 4},
        {"_id": 3, "v": [1], "mixed": None},
        {"_id": 4, "v": True, "mixed": 1.5},
    ], [[{"$group": {"_id": None, "sum": {"$sum": "$v"}, "avg": {"$avg": "$v"},
                     "wide": {"$sum": "$big"}, "floating": {"$sum": "$mixed"},
                     "absent": {"$sum": "$other"}, "empty": {"$avg": "$other"}}}],
        [{"$match": {"_id": {"$lt": 3}}}, {"$group": {"_id": 1, "wide": {"$sum": "$mixed"}}}]])
