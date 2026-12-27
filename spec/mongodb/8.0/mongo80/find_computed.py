"""Published computed projections and command bindings across a find cursor."""

from dataclasses import replace

from .client import Client
from .model import Model
from .terms import Millis, require


FIELDS = "find.computed_fields"
BOUND = "find.computed_scope"
CLIENT = "client.computed_cursor"


def inventory():
    rows = [{"_id": n, "item": label, "status": tag, "size": {"h": h, "w": w, "uom": unit}}
            for n, (label, tag, h, w, unit) in enumerate((
                ("journal", "A", 14, 21, "cm"), ("planner", "D", 30, 22.85, "cm"),
                ("sheet", "X", 8, 11, "in")))]
    status = {"$switch": {"branches": [{"case": {"$eq": ["$status", k]}, "then": new}
                                        for k, new in (("A", "Available"), ("D", "Discontinued"))],
                          "default": "No status found"}}
    area = {"$concat": [{"$toString": {"$multiply": ["$size.h", "$size.w"]}}, " ", "$size.uom"]}
    projection = {"_id": 0, "item": 1, "status": status, "area": area, "reportNumber": {"$literal": 1}}
    return rows, [({}, {"projection": projection})]


def reports():
    rows = [
        {"_id": 1, "name": {"first": "Lia", "last": "Lo", "aka": "Lin"}, "birth": Millis(0),
         "contribs": ["data"], "awards": [2, 4]},
        {"_id": 2, "name": {"first": "Uma", "last": "Gill", "aka": None}, "awards": "pending"},
        {"_id": 3, "name": {"first": "Ivo", "last": "Moss"}, "contribs": []}]
    full = {"$concat": [{"$ifNull": ["$name.aka", "$name.first"]}, " ", "$name.last"]}
    count = {"$cond": {"if": {"$isArray": "$awards"}, "then": {"$size": "$awards"}, "else": 0}}
    projection = {"_id": 0, "name": full, "birth": 1, "contribs": 1, "awards": count,
                  "reportDate": {"$dateToString": {"date": Millis(951782400000), "format": "%Y-%m-%d"}},
                  "reportBy": "reviewer", "reportNumber": {"$literal": 1}}
    return rows, [({}, {"projection": projection})]


def bound():
    rows = [{"_id": n, "v": n, "points": [n, n + 1]} for n in range(5)]
    projection = {
        "v": {"$add": ["$v", "$$delta"]},
        "copy": ["$v", "$$delta", "$missing"],
        "summary": {"state": "active", "total": {"$sum": "$points"}},
        "local": {"$let": {"vars": {"delta": {"$add": ["$$delta", 1]}}, "in": "$$delta"}},
        "include": {"$cond": [{"$gt": ["$v", "$$minimum"]}, {"$literal": True}, "$$REMOVE"]}}
    query = {"$expr": {"$gte": ["$v", "$$minimum"]}}
    return rows, [(query, {"projection": projection, "let": {"delta": d, "minimum": v}})
                  for d, v in ((10, 0), (-2, 2))]


CASES = (inventory, reports, bound)


def history(example, *, driver):
    title = "computed_find_" + example.__name__
    rows, queries = example()
    model = Client(title) if driver else Model(title, title)
    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": title, "documents": rows})
    for selector, settings in queries:
        opts = {"sort": {"_id": 1}, "batchSize": 2, **settings}
        if driver:
            model.find(selector, **opts)
            last = model.calls[-1]
            model.calls[-1] = replace(last, rules=(*last.rules, CLIENT))
        else:
            cursor = model.issue({"find": title, "filter": selector, **opts})
            require(cursor is not None, "projected rows span batches")
            last = model.steps[-1]
            rule = BOUND if example == bound else FIELDS
            model.steps[-1] = replace(last, rules=(*last.rules, rule))
            while cursor is not None:
                cursor = model.issue({"getMore": cursor, "collection": title, "batchSize": 2})
    if driver:
        model.find({}, sort={"_id": 1})
    else:
        model.issue({"find": title, "sort": {"_id": 1}})
    return model.finish()


def histories():
    for example in CASES:
        yield history(example, driver=False)


def clients():
    for example in CASES:
        yield history(example, driver=True)
