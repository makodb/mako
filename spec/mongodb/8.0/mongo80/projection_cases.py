"""Operator projections, rejection before mutation and C option forwarding."""

from .atomic_client import AtomicClient
from .histories import read_all
from .model import Model


def documents():
    data = [([1, 7, 9, 6], [0, 1, 1, 0]), ([8, 2, 7], [0, 0, 1]), ([2, 4], [1, 1])]
    rows = []
    for i, (points, teams) in enumerate(data, 1):
        games = [{"score": n, "team": t} for n, t in zip(points, teams, strict=True)]
        rows.append({"_id": i, "games": games, "rank": 4 - i, "points": points,
                     "details": {"points": points, "color": "blue"}})
    return rows


def base(name):
    m = Model("projection-" + name, "proj_" + name)
    m.issue({"insert": m.collection, "documents": documents()})
    return m


def conditions():
    return {"score": {"$gt": 5}, "team": 1}


def invalid():
    yield "terminal", {"games.$.score": 1}
    yield "unique", {"games.$": 1, "points.$": 1}
    yield "combine", {"games.$": {"$slice": 1}}
    yield "collision", {"games": {"$slice": 1}, "games.score": 0}
    yield "parent", {"details": 1, "details.color": 1}
    yield "mix", {"rank": 0, "points": 1}
    yield "empty", {"": 0}
    yield "take", {"points": {"$slice": [1, -2]}}
    yield "text", {"games": {"$elemMatch": {"$text": {"$search": "score"}}}}


def histories():
    m = base("position")
    read = {"find": m.collection, "sort": {"rank": 1, "_id": 1}}
    selector = {"points": {"$gt": 5}}
    m.issue({**read, "filter": selector, "projection": {"points.$": 1, "rank": 1}})
    m.issue({**read, "filter": selector, "projection": {"games.$": 1, "_id": 0}})
    m.issue({**read, "filter": {"games.score": {"$gt": 5}}, "projection": {"games.$": 1}})
    cursor = m.issue({**read, "filter": {"games": {"$elemMatch": conditions()}},
                      "projection": {"games.$": True}, "batchSize": 1})
    m.issue({"getMore": cursor, "collection": m.collection})
    read_all(m)
    yield m.finish()

    m = base("element")
    read = {"find": m.collection, "sort": {"_id": 1}}
    m.issue({**read, "projection": {"games": {"$elemMatch": conditions()}, "rank": 1}})
    m.issue({**read, "filter": {"rank": {"$gte": 1}},
             "projection": {"points": {"$elemMatch": {"$gt": 5, "$lt": 8}}}})
    m.issue({**read, "projection": {"rank": -2, "games": True, "_id": False}})
    read_all(m)
    yield m.finish()

    m = base("slice")
    read = {"find": m.collection, "sort": {"_id": 1}}
    for spec in (1, -2, 8, -8, [1, 2], [8, 2], [-2, 1], [-8, 2]):
        m.issue({**read, "projection": {"points": {"$slice": spec}}})
    for fields in ({"rank": 1}, {"_id": 0}, {"rank": 0}, {}):
        m.issue({**read, "projection": {**fields, "details.points": {"$slice": [-2, 1]}}})
    read_all(m)
    yield m.finish()

    m = base("images")
    command = {"findAndModify": m.collection, "query": {"_id": 1}, "update": {"$inc": {"rank": 1}}}
    m.issue({**command, "fields": {"games": {"$elemMatch": conditions()}, "rank": 1}})
    m.issue({**command, "new": True, "fields": {"rank": 1, "details.points": {"$slice": 2}}})
    m.issue({"findAndModify": m.collection, "query": {"_id": 2}, "remove": True,
             "fields": {"_id": 0, "points": {"$slice": [1, 1]}}})
    read_all(m)
    yield m.finish()

    for name, spec in invalid():
        m = base(name)
        m.issue({"find": m.collection, "filter": {"games.score": 7}, "sort": {"_id": 1}, "projection": spec})
        if name in ("collision", "parent", "mix", "empty"):
            m.issue({"findAndModify": m.collection, "query": {"_id": 1},
                     "fields": spec, "update": {"$set": {"rank": 99}}})
        read_all(m)
        yield m.finish()


def clients():
    c = AtomicClient("proj")
    c.insert(documents(), many=True)
    sort = {"_id": 1}
    c.find({}, sort=sort, projection={"rank": True, "_id": False})
    c.find({"games.score": 7}, sort=sort, projection={"games.$": 1})
    c.find({}, sort=sort, projection={"games": {"$elemMatch": conditions()}, "rank": 1}, batchSize=2)
    c.find({}, sort=sort, projection={"points": {"$slice": -1}})
    c.modify("findOneAndUpdate", {"filter": {"_id": 2}, "update": {"$inc": {"rank": 2}},
                                  "returnDocument": "After",
                                  "projection": {"rank": 1, "games": {"$elemMatch": conditions()}}})
    c.find({}, sort=sort)
    yield c.finish()
