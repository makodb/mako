"""Correlated and equality joins, union multiplicity and inline sources."""

from .aggregation import database
from .client import Call, Client, ClientHistory, event
from .model import Model
from .terms import Contains, History, require


def orders():
    return [{"_id": 1, "item": 2, "need": 5, "matches": "old"},
            {"_id": 2, "item": [2, 3, 2], "need": 4},
            {"_id": 3, "item": 7, "need": 20},
            {"_id": 4, "need": 8}, {"_id": 5, "item": None, "need": 1}]


def stock():
    return [{"_id": 11, "sku": 2, "qty": 3}, {"_id": 12, "sku": 2, "qty": 8},
            {"_id": 13, "sku": 3, "qty": 5}, {"_id": 14, "qty": 8},
            {"_id": 15, "sku": None, "qty": 6}]


def equality(source):
    return {"from": source, "localField": "item", "foreignField": "sku", "as": "matches"}


def eligible(source):
    return {"$lookup": {**equality(source), "let": {"minimum": "$need"}, "pipeline": [
        {"$match": {"$expr": {"$gte": ["$qty", "$$minimum"]}}},
        {"$sort": {"_id": 1}}, {"$project": {"qty": 1}}]}}


def sorted_rows(*stages):
    return [*stages, {"$sort": {"_id": 1}}]


class Pair:
    def __init__(self, name, first, second):
        self.name = "join_" + name
        self.db = "catalog_" + self.name
        self.local = Model(name, "orders", self.db)
        self.other = Model(name, "stock", self.db)
        self.local.issue({"insert": "orders", "documents": first})
        self.other.issue({"insert": "stock", "documents": second})
        self.steps = [*self.local.steps, *self.other.steps]

    def run(self, stages, *, size=None, **opts):
        m = self.local
        cursor = {} if size is None else {"batchSize": size}
        sources = {self.other.collection: list(self.other.state.data.values())}
        handle = m.issue({"aggregate": m.collection, "pipeline": stages, "cursor": cursor, **opts},
                         sources=sources)
        self.steps.append(m.steps[-1])
        if handle:
            require(m.issue({"getMore": handle, "collection": m.collection}) is None, "one continuation")
            self.steps.append(m.steps[-1])

    def finish(self):
        for m in (self.local, self.other):
            m.issue({"find": m.collection, "sort": {"_id": 1}})
            self.steps.append(m.steps[-1])
        return History(self.name, tuple(self.steps))


def comparisons():
    p = Pair("equal", orders(), stock())
    p.run(sorted_rows({"$lookup": equality("stock")}))
    p.run(sorted_rows(eligible("stock")), size=2)
    p.run(sorted_rows({"$lookup": {**equality("stock"), "pipeline": [
        {"$sort": {"_id": 1}}, {"$limit": 1}]}}))
    p.run(sorted_rows({"$lookup": {"from": "stock", "as": "matches", "pipeline": [
        {"$match": {"qty": 8}}, {"$sort": {"_id": -1}}]}}))
    return p.finish()


def correlated():
    p = Pair("correlated", orders(), stock())
    selector = {"$match": {"$expr": {"$eq": ["$qty", "$$want"]}}}
    inner = {"$lookup": {"from": "stock", "as": "same", "pipeline": [selector, {"$count": "n"}]}}
    p.run(sorted_rows({"$lookup": {"from": "stock", "let": {"want": "$need"}, "as": "matches",
                                  "pipeline": [selector, inner, {"$sort": {"_id": 1}}]}}))
    p.run(sorted_rows({"$lookup": {"from": "stock", "as": "matches",
                                  "pipeline": [selector, {"$count": "n"}]}}), let={"want": 8})
    return p.finish()


def inline():
    p = Pair("inline", orders(), stock())
    p.run(sorted_rows({"$lookup": {"as": "matches", "let": {"n": "$need"},
                                   "pipeline": [{"$documents": [{"v": "$$n"}, {"v": 0}]},
                                                {"$sort": {"v": 1}}]}}))
    p.run(sorted_rows({"$unionWith": {"pipeline": [{"$documents": [{"_id": 9}, {"_id": 10}]},
                                                   {"$match": {"_id": 10}}]}}))
    return p.finish()


def union():
    p = Pair("union", [{"_id": 1, "x": 1}, {"_id": 2, "x": 3}],
             [{"_id": 1, "x": 1}, {"_id": 3, "x": 8}])
    p.run([{"$unionWith": "stock"}])
    p.run([{"$unionWith": {"coll": "stock", "pipeline": [{"$match": {"x": 1}}]}},
           {"$group": {"_id": "$x", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}])
    p.run([{"$unionWith": {"coll": "stock"}}, {"$count": "n"}])
    return p.finish()


def prohibited():
    p = Pair("prohibited", orders(), stock())
    for name, key, args in (("$lookup", "from", {"as": "hits"}), ("$unionWith", "coll", {})):
        for explicit, first in ((True, {"$documents": [{"x": 1}]}), (False, {"$match": {"x": 1}}),
                                (True, {"$out": "sink"}), (True, {"$merge": "sink"})):
            namespace = {key: "stock"} if explicit else {}
            p.run([{name: {**args, **namespace, "pipeline": [first]}}])
    p.run([{"$documents": [{"x": 1}]}])
    p.run([{"$match": {"_id": 1}}, {"$documents": [{"x": 1}]}])
    p.local.issue({"listCollections": 1, "nameOnly": True, "filter": {"name": "sink"}})
    p.steps.append(p.local.steps[-1])
    return p.finish()


def docs():
    return [{"$documents": [{"_id": 2, "n": 4}, {"_id": 1, "n": 8}]}, {"$sort": {"_id": 1}}]


def histories():
    yield comparisons()
    yield correlated()
    yield inline()
    yield union()
    yield prohibited()
    m = Model("join_documents", "unused")
    m.issue({"aggregate": 1, "cursor": {}, "pipeline": docs()})
    m.issue({"aggregate": 1, "cursor": {}, "let": {"n": 8},
             "pipeline": [{"$documents": [{"x": "$$n"}, {"x": 5}]},
                          {"$group": {"_id": 1, "sum": {"$sum": "$x"}}}]})
    yield m.finish()


def clients():
    calls = []
    for wrapped in (True, False):
        stages = docs()
        request = {"api": "mongoc_database_aggregate", "collection": "unused",
                   "pipeline": {"pipeline": stages} if wrapped else stages, "opts": {}}
        started = event({"aggregate": 1, "pipeline": stages, "cursor": {}})
        result = Contains({"success": True, "events": [started], "rows": database(stages, set())}, ("error",))
        calls.append(Call(("client.monitor", "client.database_aggregate"), "aggregate", request, result))
    yield ClientHistory("driver-documents", tuple(calls))

    local, other = Client("join_orders"), Client("join_stock")
    local.insert(orders(), many=True)
    other.insert(stock(), many=True)
    sources = {other.collection: list(other.data.values())}
    local.aggregate(sorted_rows(eligible(other.collection)), batchSize=2, sources=sources)
    local.aggregate([{"$unionWith": other.collection}, {"$count": "total"}], sources=sources)
    other.find({}, sort={"_id": 1})
    local.find({}, sort={"_id": 1})
    yield ClientHistory("driver-joins", (local.calls[0], other.calls[0], *local.calls[1:], other.calls[-1]))
