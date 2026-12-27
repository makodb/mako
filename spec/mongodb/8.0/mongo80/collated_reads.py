"""Paired raw and C collection reads over a case's rows, filters and explicit collations."""

from dataclasses import replace

from .client import Client
from .histories import read_all
from .model import Model


def wire(case, name):
    m = Model(name, "items", "read_" + name)
    m.issue({"insert": m.collection, "documents": case.rows()})
    for selector, mode in case.selections():
        for direction in (1, -1):
            sort = {"label": direction, "_id": 1}
            m.issue({"find": m.collection, "filter": selector, "sort": sort, "collation": mode})
            m.issue({"aggregate": m.collection, "pipeline": [{"$match": selector}, {"$sort": sort}],
                     "cursor": {}, "collation": mode})
        if selector:
            m.issue({"count": m.collection, "query": selector, "collation": mode})
    read_all(m)
    return m.finish()


def client(case, name, rule):
    c = Client(name)
    c.insert(case.rows(), many=True)
    for selector, mode in case.selections():
        for direction in (1, -1):
            sort = {"label": direction, "_id": 1}
            c.find(selector, sort=sort, collation=mode)
            c.aggregate([{"$match": selector}, {"$sort": sort}], collation=mode, wrapped=direction == -1)
        if selector:
            c.count(selector, collation=mode)
    c.find({}, sort={"_id": 1})
    for i, call in enumerate(c.calls):
        if "client.collated_read" in call.rules:
            c.calls[i] = replace(call, rules=(*call.rules, rule))
    return c.finish()
