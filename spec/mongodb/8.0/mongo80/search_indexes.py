"""Unavailability of hosted search indexes on a self-managed replica."""

from dataclasses import replace

from .client import Client
from .model import Model
from .terms import Contains, Kind, Number, Step, TextIncludes, require


ATLAS = TextIncludes(("Atlas",))
ERROR = Contains({"ok": Number(0), "errmsg": ATLAS}, ("cursor",))
CLIENT_ERROR = Contains({"domain": "server", "message": ATLAS, "code": Kind.INTEGER})
NAME = "test index"
INDEX_ID = "65e0fc6a974415ab2fc00011"
REJECTION = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}, ("cursor",))
SERVER_ERROR = Contains({"domain": "server", "message": Kind.NONEMPTY, "code": Kind.INTEGER})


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


def valid_selector(request):
    values = [request[key] for key in ("id", "name") if key in request]
    return len(values) == 1 and type(values[0]) is str


def standard(mapping, **settings):
    require(type(mapping) is dict and type(mapping.get("dynamic", False)) is bool, "dynamic mapping flag")
    require(mapping.get("dynamic", False) or type(mapping.get("fields")) is dict and mapping["fields"],
            "explicit mappings when dynamic is absent or false")
    require(type(settings.get("storedSource", False)) in (bool, dict), "stored source flag or document")
    for field in ("synonyms", "analyzers"):
        require(type(settings.get(field, [])) is list, "array of " + field)
    return {"mappings": mapping, **settings}


def definitions(collection):
    text = {"type": "string", "analyzer": "lucene.french"}
    french = standard({"fields": {"subject": {"fields": {"fr": text}, "type": "document"}}})
    yield {"createSearchIndexes": collection, "indexes": [{"name": "frenchIndex01", "definition": french}]}
    title = {"type": "string", "analyzer": "lucene.simple"}
    static = standard({"fields": {"title": title}})
    dynamic = standard({"dynamic": True})
    yield {"createSearchIndexes": collection, "indexes": [
        {"name": "searchIndex02", "definition": static},
        {"name": "searchIndex03", "definition": dynamic}]}
    stored = standard({"dynamic": True}, storedSource={"exclude": ["directors", "imdb.rating"]})
    yield {"updateSearchIndex": collection, "name": "searchIndex01", "definition": stored}
    synonym = {"name": "terms", "source": {"collection": "terms"}, "analyzer": "lucene.french"}
    full = standard({"dynamic": False, "fields": {"subject": text}}, analyzer="lucene.french",
                    searchAnalyzer="lucene.french", storedSource=True, analyzers=[], synonyms=[synonym])
    yield {"createSearchIndexes": collection, "indexes": [{"name": "named", "definition": full}]}
    yield {"updateSearchIndex": collection, "name": "named", "definition": full}


def cases(collection):
    for req in requests(collection):
        yield req, "search.list" if "aggregate" in req else "search.modify", ERROR
    for changes in ({"updateSearchIndex": collection, "definition": {"mappings": {"dynamic": True}}},
                    {"dropSearchIndex": collection}):
        for selector in ({"id": INDEX_ID}, {}, {"id": INDEX_ID, "name": NAME}):
            rule = "search.identifier" if valid_selector(selector) else "search.selector"
            yield {**changes, **selector}, rule, REJECTION
    for request in definitions(collection):
        yield request, "search.definition", REJECTION


def histories():
    for i, (req, key, error) in enumerate(cases("places")):
        name = f"hosted_index_{i}"
        m = Model(name, "places", "catalog_" + name, profile="replica")
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "title": "title"}]})
        m.steps.append(Step(("wire.frame", "wire.body", key), {**req, "$db": m.database}, error))
        m.issue({"listIndexes": m.collection})
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        yield m.finish()


def clients():
    for i, (request, rule, error) in enumerate(cases("places")):
        c = Client(f"hosted_index_{i}")
        c.insert([{"_id": 1, "title": "title"}])
        req = {**request, next(iter(request)): c.collection}
        if "aggregate" in req:
            cmd = {**req, "cursor": {k: Number(v, True) for k, v in req["cursor"].items()}, "$db": "contract"}
            c.call("aggregate", {"pipeline": req["pipeline"], "opts": req["cursor"]},
                   ("client.search_list", "client.search_db"), [cmd], absent=("batchSize",), success=False,
                   error=CLIENT_ERROR, rows=[])
        elif rule == "search.modify":
            c.call("command_simple", {"command": req}, ("client.search_modify", "client.search_db"),
                   [{**req, "$db": "contract"}],
                   absent=("id",), success=False, reply=ERROR, error=CLIENT_ERROR)
        else:
            absent = tuple(k for k in ("id", "name") if k not in req)
            key = "client.search_definition" if rule == "search.definition" else "client.search_selector"
            c.call("command_simple", {"command": req}, (key,), [req],
                   absent=absent, success=False, reply=error, error=SERVER_ERROR)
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
        m.steps.append(Step(("wire.frame", "wire.body", rule), req, REJECTION))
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
