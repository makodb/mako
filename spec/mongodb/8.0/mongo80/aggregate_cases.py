"""Standalone read-only pipeline witnesses and state preservation checks."""

from dataclasses import replace

from .model import Model
from .terms import Bag, Contains, Long, SourceReview, ok, require, same_pattern


def run(name, documents, pipelines, *, database="contract"):
    m = Model("aggregate-" + name, "agg_" + name, database)
    c = m.collection
    m.issue({"insert": c, "documents": documents}, sequence="documents")
    for stages in pipelines:
        m.issue({"aggregate": c, "pipeline": stages, "cursor": {}})
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def compared_projection(name, rows, pipeline, alternate, anchor, comparison):
    """Run a collection projection with a second prediction on the same C result."""
    from .client import Client

    c = Client(name)
    c.insert(rows, many=True)
    c.aggregate(pipeline)
    compare_aggregate(c, alternate, anchor, comparison)
    c.find({}, sort={"_id": 1})
    return c.finish()


def compare_aggregate(c, alternate, anchor, comparison):
    """Bind one independent row prediction to the latest aggregation."""
    from .client import ComparedCall

    call = c.calls[-1]
    require(call.command == "aggregate", "last C call is an aggregate")
    require(not same_pattern(call.expect.fields["rows"], alternate), "distinct projected rows")
    anchored = replace(call, rules=(*call.rules, anchor))
    other = replace(call.expect, fields={**call.expect.fields, "rows": alternate})
    c.calls[-1] = ComparedCall.alongside(anchored, comparison, other)


def published(history, rule, comparison, index=1):
    """Score an independent published reply on the same aggregate and preserve the readback."""
    attempt = history.steps[index]
    require(attempt.command == "aggregate" and attempt.review is None, "single aggregate comparison")
    if type(comparison) in (list, Bag):
        ns = attempt.request["$db"] + "." + attempt.request["aggregate"]
        comparison = ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": comparison}))
    require(type(comparison) is Contains and not same_pattern(comparison, attempt.expect),
            f"distinct published reply for {rule}")
    step = replace(attempt, review=SourceReview(rule, comparison))
    return replace(history, steps=(*history.steps[:index], step, *history.steps[index + 1:]))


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

    yield from reshape_histories()


def reshape_histories():
    docs = [
        {"_id": 1, "n": 1, "opt": None, "address": {"city": "A"}},
        {"_id": 2, "n": 4, "opt": False, "address": {"city": "B"}},
        {"_id": 3, "n": 7, "address": {"city": "C"}},
    ]
    yield run("transform", docs, [
        [{"$sort": {"_id": 1}},
         {"$addFields": {"n": 5, "old": "$n", "name": "$address.city"}},
         {"$set": {"new": "$n", "opt": {"$ifNull": ["$opt", "$missing", "fallback"]}}},
         {"$unset": ["n", "address"]}],
        [{"$sort": {"_id": 1}},
         {"$project": {"_id": 0, "constant": {"$literal": 1}, "path": {"$literal": "$n"},
                       "copy": "$$CURRENT.address", "pair": ["$_id", "$absent"],
                       "optional": {"$cond": [{"$gt": ["$n", 2]}, "$$ROOT.n", "$$REMOVE"]}}}],
        [{"$sort": {"_id": 1}}, {"$replaceRoot": {"newRoot": "$address"}}],
        [{"$sort": {"_id": 1}}, {"$replaceWith": {"v": "$n", "city": "$address.city"}}],
        [{"$unset": "address"}, {"$sort": {"_id": 1}}],
    ])
    yield run("conditional", docs, [
        [{"$sort": {"_id": 1}}, {"$project": {
            "sign": {"$cmp": ["$n", 4]}, "null": {"$eq": ["$opt", None]},
            "notNull": {"$ne": ["$opt", None]}, "lt": {"$lt": ["$n", 4]},
            "le": {"$lte": ["$n", 4]}, "gt": {"$gt": ["$n", 4]}, "ge": {"$gte": ["$n", 4]},
            "choice": {"$cond": {"if": {"$eq": ["$n", 4]}, "then": False, "else": "$n"}},
            "class": {"$switch": {"branches": [
                {"case": {"$gt": ["$n", 4]}, "then": "high"},
                {"case": {"$gte": ["$n", 4]}, "then": "mid"}], "default": "low"}},
        }}],
    ])
    m = Model("aggregate-scope", "agg_scope")
    c = m.collection
    m.issue({"insert": c, "documents": docs})
    m.issue({"aggregate": c, "cursor": {}, "let": {"sample": {"$rand": {}}},
             "pipeline": [{"$match": {"_id": 1}}, {"$project": {"random": "$$sample"}}]})
    m.issue({"aggregate": c, "cursor": {}, "let": {"threshold": 4, "prefix": {"$literal": "$x"}},
             "pipeline": [
                 {"$match": {"$expr": {"$gte": ["$n", "$$threshold"]}}},
                 {"$sort": {"_id": 1}},
                 {"$project": {"prefix": "$$prefix", "outer": "$$threshold", "local": {
                     "$let": {"vars": {"threshold": 0, "old": "$$threshold"},
                              "in": ["$$old", "$$threshold", "$n"]}}}},
             ]})
    m.issue({"find": c, "sort": {"_id": 1}})
    yield m.finish()
