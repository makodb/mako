"""Unavailability of hosted search indexes on a self-managed replica."""

from dataclasses import replace

from .client import Client
from .model import Model
from .terms import Contains, Kind, Number, Step, TextIncludes


ATLAS = TextIncludes(("Atlas",))
ERROR = Contains({"ok": Number(0), "errmsg": ATLAS}, ("cursor",))
CLIENT_ERROR = Contains({"domain": "server", "message": ATLAS, "code": Kind.INTEGER})
NAME = "test index"


def requests(collection):
    definition = {"mappings": {"dynamic": True}}
    search = {"definition": definition, "type": "search"}
    vector = {"type": "vector", "path": "plot_embedding", "numDimensions": 1536,
              "similarity": "euclidean"}
    embedding = {"definition": {"fields": [vector]}, "name": NAME, "type": "vectorSearch"}
    for models in ([], [search], [{**search, "name": NAME}], [embedding]):
        yield {"createSearchIndexes": collection, "indexes": models}
    yield {"updateSearchIndex": collection, "name": NAME, "definition": {}}
    yield {"dropSearchIndex": collection, "name": NAME}
    for selector, cursor in (({}, {}), ({"name": NAME}, {}), ({"name": NAME}, {"batchSize": 10})):
        yield {"aggregate": collection, "cursor": cursor, "pipeline": [{"$listSearchIndexes": selector}]}


def histories():
    for i, req in enumerate(requests("places")):
        name = f"hosted_index_{i}"
        m = Model(name, "places", "catalog_" + name, profile="replica")
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "title": "title"}]})
        key = "search.list" if "aggregate" in req else "search.modify"
        m.steps.append(Step(("wire.frame", "wire.body", key), {**req, "$db": m.database}, ERROR))
        m.issue({"listIndexes": m.collection})
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        yield m.finish()


def clients():
    for i, request in enumerate(requests("places")):
        c = Client(f"hosted_index_{i}")
        c.insert([{"_id": 1, "title": "title"}])
        req = {**request, next(iter(request)): c.collection}
        if "aggregate" in req:
            cmd = {**req, "cursor": {k: Number(v, True) for k, v in req["cursor"].items()}}
            c.call("aggregate", {"pipeline": req["pipeline"], "opts": req["cursor"]},
                   ("client.search_list",), [cmd], absent=("batchSize",), success=False,
                   error=CLIENT_ERROR, rows=[])
        else:
            c.call("command_simple", {"command": req}, ("client.search_modify",), [req],
                   success=False, reply=ERROR, error=CLIENT_ERROR)
        c.find({}, sort={"_id": 1})
        yield replace(c.finish(), profile="replica")


# The manual's rank-fusion inputs supply the argument forms. This deployment
# has no hosted service. No result ordering, scoring or metadata is inferred.
def hosted_stages():
    text = {"index": "titles", "text": {"query": "garden", "path": "title"}}
    yield {"$search": text}
    yield {"$searchMeta": text}
    yield {"$vectorSearch": {"index": "directions", "path": "embedding", "queryVector": [0.0, 1.0],
                             "numCandidates": 500, "limit": 20}}


def pipelines():
    for spec in hosted_stages():
        yield "search." + next(iter(spec))[1:].lower(), [spec]
        yield "search.facet", [{"$facet": {"results": [spec]}}]
        if "$vectorSearch" in spec:
            yield "search.vector_lookup", [{"$lookup": {"from": "titles", "as": "matches", "pipeline": [spec]}}]


def example():
    return {"_id": 1, "title": "garden", "embedding": [0.0, 1.0]}


def stage_histories():
    for index, (rule, pipeline) in enumerate(pipelines()):
        name = "hosted_stage_" + str(index)
        m = Model(name, "titles", "catalog_" + name, profile="replica")
        m.issue({"insert": m.collection, "documents": [example()]})
        req = {"aggregate": m.collection, "cursor": {}, "pipeline": pipeline, "$db": m.database}
        rejected = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}, ("cursor",))
        m.steps.append(Step(("wire.frame", "wire.body", rule), req, rejected))
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        yield m.finish()


def stage_clients():
    for index, stage in enumerate(hosted_stages()):
        c = Client("hosted_stage_" + str(index))
        c.insert([example()])
        command = {"aggregate": c.collection, "cursor": {}, "pipeline": [stage]}
        error = Contains({"domain": "server", "code": Kind.INTEGER, "message": Kind.NONEMPTY})
        c.call("aggregate", {"pipeline": [stage], "opts": {}}, ("client.hosted_stage",), [command],
               absent=("batchSize",), success=False, error=error, rows=[])
        c.find({}, sort={"_id": 1})
        yield replace(c.finish(), profile="replica")
