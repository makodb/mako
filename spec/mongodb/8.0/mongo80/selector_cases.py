"""Top-level $expr scopes, boolean conversion, conditional selection and ordered failure."""

from dataclasses import replace

from .array_cases import project
from .atomic_client import AtomicClient
from .decimal128 import parse
from .model import Model
from .path_cases import annotate, pipeline
from .terms import Binary, Contains, Kind, Long, Millis, Number, Step, Undefined, require
from .writes import write_error

ORDER = {"_id": 1}
IDS = {"_id": 1}
BOUND = {"floor": 2}
PAIR = {"$expr": {"$lt": ["$x", "$y"]}}
GATE = {"$expr": {"$gte": ["$x", "$$floor"]}}
FIELD = {"active": True}


def numbers():
    return [{"_id": i, "x": i, "y": square, "active": i % 2 == 0}
            for i, square in enumerate((0, 1, 4, 9, 16, 25))]


def coercions():
    values = [None, Undefined(), False, 0, Long(0), -0.0, parse("-0.00"), True, -1, Long(1), 0.5,
              parse("1E-6176"), parse("NaN"), "", "false", [], [False], {}, Binary(b"", 0), Millis(0)]
    return [{"_id": 0}] + [{"_id": i, "v": v} for i, v in enumerate(values, 1)]


def dimensions():
    return [{"_id": i, "a": a, "b": b} for i, (a, b) in enumerate((
        (1, 1), ([1], 1), (1, [1]), ([1, 2], [1]), ([1], [1]), (None, []), ([], None),
        ({"n": 1}, {"n": 2}), ({"a": 1, "b": 2}, {"b": 2, "a": 1})))] + [
            {"_id": 9}, {"_id": 10, "a": None}, {"_id": 11, "b": None}]


def cases():
    square = {"$expr": {"$eq": ["$y", {"$multiply": ["$x", "$x"]}]}}
    weighted = {"$cond": {"if": "$active", "then": "$y", "else": "$x"}}
    yield "fields", numbers(), [
        PAIR, {**FIELD, **PAIR}, {"$and": [FIELD, PAIR]},
        {"$or": [{"x": 0}, PAIR]}, {"$nor": [FIELD, PAIR]},
        {"$or": [{"$and": [FIELD, PAIR]}, {"x": 1}]},
        {"$and": [{"$or": [{"x": 1}, PAIR]}, {"$nor": [{"y": 16}, {"x": 5}]}]},
        square, {"$expr": {"$gt": [weighted, 4]}},
        {"$expr": {"$or": [{"$eq": ["$x", 3]}, {"$and": ["$active", {"$gt": ["$y", 5]}]}]}},
        {"$expr": {"$eq": ["$$ROOT.x", "$$CURRENT.y"]}},
        {"$expr": {"$gt": [10, 2]}}, {"$expr": {"$gt": [2, 10]}}
    ], "selector.logical"
    yield "truth", coercions(), [
        {"$expr": "$v"}, {"$expr": {"$not": ["$v"]}}, {"$expr": {"$and": ["$v", True]}},
        {"$expr": {"$or": ["$v", False]}}, {"$expr": {"$ifNull": ["$v", True]}},
        {"$expr": {"$cond": ["$v", 0, 1]}}, {"$or": [{"_id": 0}, {"$expr": "$v"}]}
    ], "selector.boolean"
    yield "whole", dimensions(), [
        *({"$expr": {kind: ["$a", "$b"]}} for kind in ("$eq", "$ne", "$lt", "$lte", "$gt", "$gte")),
        {"$expr": {"$eq": ["$a", 1]}}, {"a": 1, "$expr": {"$ne": ["$a", 1]}},
        {"$expr": {"$eq": ["$a", None]}}, {"a": None, "$expr": {"$ne": ["$a", None]}}
    ], "selector.whole"


def classify():
    return project(flag={"$cond": ["$v", True, False]}, negated={"$not": ["$v"]},
                   decision={"$switch": {"branches": [{"case": "$v", "then": "first"},
                                                       {"case": True, "then": "second"}], "default": "none"}},
                   fallback={"$ifNull": ["$v", "absent"]})


def start(name, rows):
    m = Model("selector_" + name, "records", "selector_" + name)
    m.issue({"insert": m.collection, "documents": rows}, sequence="documents")
    return m


def finish(m):
    m.issue({"find": m.collection, "sort": ORDER})
    return m.finish()


def reads(name, rows, selectors, rule):
    m = start(name, rows)
    for query in selectors:
        for request in ({"find": m.collection, "filter": query, "projection": IDS, "sort": ORDER},
                        {"aggregate": m.collection, "pipeline": pipeline(query), "cursor": {}},
                        {"count": m.collection, "query": query},
                        {"distinct": m.collection, "key": "_id", "query": query}):
            m.issue(request)
            annotate(m, rule)
    if name == "truth":
        m.issue({"aggregate": m.collection, "pipeline": classify(), "cursor": {}})
        annotate(m, rule)
    return finish(m)


def branch():
    return {"$or": [{"$and": [FIELD, GATE]}, {"x": 1}]}


def constants():
    m = start("bound", numbers())
    cursor = m.issue({"find": m.collection, "filter": branch(), "let": BOUND,
                      "sort": ORDER, "batchSize": 2})
    m.issue({"getMore": cursor, "collection": m.collection})
    for floor in (2, 4, 7):
        m.issue({"aggregate": m.collection, "pipeline": pipeline(branch()),
                 "let": {"floor": floor}, "cursor": {}})
    return finish(m)


def mutations():
    m = start("change", numbers())
    query = {"$and": [PAIR, FIELD, GATE]}
    change = {"$inc": {"x": 10}}
    m.issue({"update": m.collection, "let": BOUND, "updates": [{"q": query, "u": change, "multi": True}]})
    m.issue({"find": m.collection, "filter": PAIR, "sort": ORDER})
    atomic = {"_id": 3, **PAIR}
    m.issue({"findAndModify": m.collection, "query": atomic, "update": change, "new": True})
    m.issue({"delete": m.collection, "let": BOUND, "deletes": [{"q": {"$and": [PAIR, GATE]}, "limit": 0}]})
    return finish(m)


def command_failure(m, rule, request):
    error = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    m.steps.append(Step(("wire.frame", "wire.body", rule), {**request, "$db": m.database}, error))


def rejected():
    m = start("invalid", [{"_id": 0, "a": [{"b": 5}]}])
    coll = m.collection
    query = {"$expr": {"$eq": ["$b", 5]}}
    bad = {"a": {"$elemMatch": query}}
    command_failure(m, "selector.element", {"find": coll, "filter": bad})
    command_failure(m, "selector.element", {"find": coll, "projection": bad})
    unbound = {"$expr": {"$eq": ["$_id", "$$unbound"]}}
    for request in ({"find": coll, "filter": unbound}, {"count": coll, "query": unbound},
                    {"distinct": coll, "key": "_id", "query": unbound},
                    {"aggregate": coll, "pipeline": [{"$match": unbound}], "cursor": {}},
                    {"findAndModify": coll, "query": unbound, "update": {"$set": {"b": 1}}}):
        command_failure(m, "selector.unbound", request)
    for selector, change, options in (
        ({"_id": 0, "$expr": {"$eq": ["$_id", 0]}}, {"$set": {"b": 6}}, {"upsert": True}),
        ({"_id": 0}, {"$pull": {"a": query}}, {}),
        ({"_id": 0}, {"$set": {"a.$[i].b": 6}}, {"arrayFilters": [{"i.b": 5, **query}]}),
    ):
        command_failure(m, "selector.restricted", {"findAndModify": coll, "query": selector,
                                                  "update": change, **options})
        item = {"q": selector, "u": change, **options}
        error = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        reply = Contains({"ok": Number(1), "n": Number(0, True), "nModified": Number(0, True),
                          "writeErrors": [error]}, ("upserted", "writeConcernError"))
        m.steps.append(Step(("wire.frame", "wire.body", "selector.restricted"),
                            {"update": coll, "updates": [item], "$db": m.database}, reply))
    return finish(m)


def ordered(command):
    """Model the successful prefix. Neither the bad item nor the suffix can mutate state."""
    require(command in ("update", "delete"), "ordered selector writes")
    m = start("prefix_" + command, numbers())
    key = command + "s"

    def item(query):
        if command == "update":
            return {"q": query, "u": {"$set": {"changed": True}}}
        return {"q": query, "limit": 1}

    first = item({"_id": 0})
    m.issue({command: m.collection, key: [first]}, sequence=key)
    step = m.steps[-1]
    request = {**step.request, key: [first, item({"$expr": "$$unbound"}), item({"_id": 1})]}
    reply = Contains({**step.expect.fields, "writeErrors": [write_error(1, 17276)]},
                     ("upserted", "writeConcernError"))
    m.steps[-1] = replace(step, request=request, expect=reply, rules=(*step.rules, "selector.prefix"))
    return finish(m)


def histories():
    yield from (reads(*case) for case in cases())
    yield constants()
    yield mutations()
    yield rejected()
    yield ordered("update")
    yield ordered("delete")


def clients():
    for name, rows, selectors, _ in cases():
        c = AtomicClient("selector_" + name)
        c.insert(rows, many=True)
        for query in selectors:
            c.find(query, projection=IDS, sort=ORDER)
            c.aggregate(pipeline(query))
            c.count(query)
        if name == "truth":
            c.aggregate(classify())
        c.find({}, sort=ORDER)
        yield c.finish()
    c = AtomicClient("selector_bound")
    c.insert(numbers(), many=True)
    c.find(branch(), sort=ORDER, batchSize=2, let=BOUND)
    for floor in (2, 4, 7):
        c.aggregate(pipeline(branch()), let={"floor": floor})
    change = {"$inc": {"x": 10}}
    c.update({"$and": [PAIR, FIELD, GATE]}, change, many=True, let=BOUND)
    c.find(PAIR, sort=ORDER)
    c.modify("findOneAndUpdate", {"filter": {"_id": 3, **PAIR}, "update": change, "returnDocument": "After"})
    c.delete({"$and": [PAIR, GATE]}, many=True, let=BOUND)
    c.find({}, sort=ORDER)
    yield c.finish()
