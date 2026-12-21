"""Global counts, distinct values and aggregation on disjoint owners."""

from dataclasses import replace

from . import owners, partitions, replica
from .client import Client
from .model import Model
from .terms import History


def additions():
    return [{"_id": -9, "rank": 1, "tags": ["green", "blue"]},
            {"_id": 5, "rank": 1, "tags": ["blue", "red", "red"]},
            {"_id": 22, "rank": 3, "tags": None}, {"_id": 2, "rank": 6, "tags": None}]


def counts():
    yield {"rank": 1}, {}
    yield {"_id": {"$gte": -1, "$lte": 21}}, {"skip": 2, "limit": 4}
    yield {"rank": {"$gte": 0}}, {"skip": 20}
    for key in (0, 20, 200):
        yield {"_id": key}, {}


def groups():
    return [{"$match": {"rank": {"$gte": 0}}},
            {"$group": {"_id": "$rank", "n": {"$sum": 1}, "total": {"$sum": "$_id"}}},
            {"$sort": {"n": -1, "_id": 1}}]


def read(m, rule, request):
    token = m.issue(request)
    step = m.steps[-1]
    m.steps[-1] = replace(step, rules=(*step.rules, "partition." + rule))
    return token


def inspect(m, intervals):
    partitions.catalog(m, intervals)
    partitions.resident(m, intervals)
    for predicate, options in counts():
        read(m, "count", {"count": m.collection, "query": predicate, **options})
    for key, predicate in (("rank", {}), ("tags", {}), ("tags", {"_id": {"$gt": 0}}),
                           ("tags", {"_id": 0}), ("rank", {"_id": 20})):
        read(m, "distinct", {"distinct": m.collection, "key": key, "query": predicate})
    for pipeline in (groups(), [{"$match": {"rank": {"$lt": 0}}}, {"$count": "n"}],
                     [{"$sort": {"rank": -1, "_id": 1}}, {"$skip": 2}, {"$limit": 5},
                      {"$project": {"rank": 1}}]):
        token = read(m, "reduce", {"aggregate": m.collection, "pipeline": pipeline, "cursor": {"batchSize": 3}})
        while token:
            token = read(m, "reduce", {"getMore": token, "collection": m.collection, "batchSize": 3})


def history(*, reopen=False):
    name = "reduce_reopen" if reopen else "reduce_owners"
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=False)
    for row in additions():
        partitions.issue(m, {"insert": m.collection, "documents": [row]})
    inspect(m, intervals)
    if reopen:
        m.steps.extend(replace(s, preserve=("partitionId",)) if s.reopen_before else s for s in owners.reopen())
        inspect(m, intervals)
    return History(name, m.finish().steps, replica.SHARDS)


def client():
    c = Client("owner_groups")
    db = "route_" + c.name
    calls = partitions.client_setup(c, db)
    c.insert(additions(), many=True)
    for predicate, options in counts():
        c.count(predicate, **options)
        call = c.calls[-1]
        c.calls[-1] = replace(call, rules=(*call.rules, "client.partition_count"))
    c.aggregate(groups(), batchSize=3)
    call = c.calls[-1]
    c.calls[-1] = replace(call, rules=(*call.rules, "client.partition_reduce"))
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
