"""Live materialization, chain, write and recovery histories for standard views."""

from .client import Call, Client, ClientHistory, event
from .collation_cases import french, restaurants, SELECT, SIMPLE
from .terms import Contains, Kind
from .views import Views


def seeded(name):
    v = Views(name)
    v.issue("base", {"insert": "base", "documents": [
        {"_id": i, "k": i % 2, "x": 10 * i, "private": -i, "items": [i, 2]} for i in range(1, 6)]})
    return v


def visible(low):
    return [{"$match": {"x": {"$gte": low}}}, {"$project": {"_id": 1, "k": 1, "score": "$x"}}]


def read(name):
    return {"find": name, "sort": {"_id": 1}}


def lifecycle(reopen=False):
    v = seeded("restart" if reopen else "live")
    v.define("scores", "base", visible(20))
    v.describe("scores")
    v.describe("scores", names=True)
    v.read({**read("scores"), "limit": 1, "singleBatch": True})
    v.read({**read("scores"), "limit": 1, "batchSize": 1, "singleBatch": True})
    v.read({**read("scores"), "batchSize": 2})
    v.read({**read("scores"), "filter": {"score": {"$gt": 20}}, "skip": 1, "limit": 1,
            "projection": {"_id": 0, "score": 1}})
    v.read({"count": "scores", "query": {"k": 1}})
    v.read({"distinct": "scores", "key": "k"})
    v.read({"aggregate": "scores", "cursor": {}, "pipeline": [
        {"$group": {"_id": "$k", "total": {"$sum": "$score"}}}, {"$sort": {"_id": 1}}]})
    v.issue("base", {"update": "base", "updates": [{"q": {"_id": 1}, "u": {"$set": {"x": 35}}}]})
    v.issue("base", {"delete": "base", "deletes": [{"q": {"_id": 3}, "limit": 1}]})
    v.issue("base", {"insert": "base", "documents": [{"_id": 6, "x": 60, "k": 1}]})
    v.read(read("scores"))
    v.define("scores", "base", visible(40), modify=True)
    if reopen:
        v.issue("base", {"fsync": 1, "lock": False})
    v.read(read("scores"), reopen=reopen)
    v.describe("scores")
    v.drop("scores")
    v.describe("scores")
    v.issue("base", read("base"))
    v.define("scores", "base", visible(60))
    v.read(read("scores"))
    return v.finish()


def chain():
    v = seeded("chain")
    v.issue("other", {"insert": "other", "documents": [
        {"_id": 6, "k": 1, "x": 60}, {"_id": 7, "k": 0, "x": 90}]})
    v.define("low", "base", visible(20))
    v.define("odd", "low", [{"$match": {"k": 1}}])
    v.read(read("odd"))
    v.define("low", "other", visible(10), modify=True)
    v.describe("odd")
    v.describe("low")
    v.read(read("odd"))
    v.drop("odd")
    v.read(read("low"))
    return v.finish()


def readonly():
    v = seeded("read_only")
    v.define("mirror", "base", [])
    for request in ({"insert": "mirror", "documents": [{"_id": 8, "x": 90}]},
                    {"update": "mirror", "updates": [{"q": {"_id": 2}, "u": {"$inc": {"x": 1}}}]},
                    {"delete": "mirror", "deletes": [{"q": {"_id": 3}, "limit": 1}]},
                    {"findAndModify": "mirror", "query": {"_id": 1}, "remove": True}):
        v.reject_write(request)
        v.issue("base", read("base"))
    v.restricted("mirror")
    v.describe("mirror")
    v.describe("renamed")
    v.read(read("mirror"))
    return v.finish()


def forbidden():
    v = seeded("forbidden")
    v.define("current", "base", visible(40))
    for op in ("$out", "$merge"):
        for pipeline in ([{op: "sink"}], [{"$facet": {"branch": [{op: "sink"}]}}],
                         [{"$lookup": {"from": "base", "as": "joined", "pipeline": [{op: "sink"}]}}]):
            v.define("invalid", "base", pipeline)
            v.describe("invalid")
            v.define("current", "base", pipeline, modify=True)
            v.describe("current")
    v.describe("sink")
    v.read(read("current"))
    return v.finish()


def comparisons():
    v = Views("collation")
    v.issue("places", {"create": "places", "collation": french()})
    v.issue("places", {"insert": "places", "documents": restaurants()[:3]})
    v.define("binary", "places", [])
    v.define("words", "places", [], compare=french())
    v.define("invalid", "words", [], compare=french(2))
    v.describe("invalid")
    v.define("second", "words", [], compare=french())
    for name in ("binary", "words", "second"):
        v.describe(name)
        v.read({**read(name), "filter": SELECT})
        v.read({"count": name, "query": SELECT})
        other = french() if name == "binary" else SIMPLE
        v.read({**read(name), "filter": SELECT, "collation": other})
    return v.finish()


def arrays():
    v = Views("arrays")
    v.issue("sensors", {"insert": "sensors", "documents": [
        {"_id": i, "readings": [{"value": a}, {"value": b}], "keys": [a, b, b]}
        for i, (a, b) in enumerate(((1, 4), (2, 8), (3, 12), (1, 4)))]})
    v.define("log", "sensors", [])
    for key in ("keys", "readings.1.value", "readings.value"):
        v.issue("sensors", {"distinct": "sensors", "key": key})
        v.read({"distinct": "log", "key": key})
    return v.finish()


def histories():
    yield lifecycle()
    yield chain()
    yield readonly()
    yield forbidden()
    yield comparisons()
    yield arrays()
    v = seeded("unbounded")
    v.define("scores", "base", visible(20))
    v.read({**read("scores"), "batchSize": 1, "singleBatch": True})
    v.read(read("scores"))
    yield v.finish()

    v = seeded("natural")
    v.define("mirror", "base", [])
    v.natural("mirror")
    v.read(read("mirror"))
    yield v.finish()


def client_create(v, name, source, pipeline):
    v.define(name, source, pipeline)
    command = {k: x for k, x in v.steps[-1].request.items() if k != "$db"}
    args = {"api": "mongoc_database_create_collection", "collection": name,
            "opts": {k: x for k, x in command.items() if k != "create"}}
    reply = {"events": [event(command)], "success": name in v.views}
    if name in v.views:
        rule = "client.view_create"
        expect = Contains({**reply, "name": name}, ("error",))
    else:
        rule = "client.view_error"
        expect = Contains({**reply, "error": Contains({"message": Kind.NONEMPTY})}, ("name",))
    return Call((rule, "client.monitor"), "create", args, expect)


def clients():
    source = Client("view_base")
    dest = Client("view_scores")
    v = Views("client")
    docs = [{"_id": i, "x": 10 * i, "private": i} for i in range(1, 5)]
    source.insert(docs, many=True)
    v.issue(source.collection, {"insert": source.collection, "documents": docs})
    calls = [*source.calls,
             client_create(v, "bad_view", source.collection, [{"$merge": "unused"}]),
             client_create(v, dest.collection, source.collection, visible(20))]
    dest.data = v.model(dest.collection).state.data
    dest.find({}, sort={"_id": 1}, batchSize=2)
    dest.count({"score": {"$gte": 30}})
    dest.aggregate([{"$group": {"_id": 1, "total": {"$sum": "$score"}}}])
    calls.extend(dest.calls)
    change = {"$set": {"x": 50}}
    source.update({"_id": 1}, change)
    v.issue(source.collection, {"update": source.collection, "updates": [{"q": {"_id": 1}, "u": change}]})
    dest.data = v.model(dest.collection).state.data
    dest.find({}, sort={"_id": 1})
    yield ClientHistory("driver-views", (*calls, source.calls[-1], dest.calls[-1]))
