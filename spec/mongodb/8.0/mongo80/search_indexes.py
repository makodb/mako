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
