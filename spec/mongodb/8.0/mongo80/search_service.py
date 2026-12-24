"""MongoDB search integration with declared requests and simulated remote results.

The private service is a finite input to mongod. No indexing, ranking,
managed control plane or search daemon is assumed to have run.
"""

from dataclasses import dataclass

from . import search_indexes
from .client import Client
from .placement import cursor
from .routing import WIRE
from .terms import Bind, Contains, History, Kind, Long, Number, Ref, Step, TextIncludes, fail, ok

PROFILE = "search-peer"
SUITE = "search-service"
COLL = "titles"
UUID = Ref("collection", Kind.UUID)
TEXT = {"mappings": {"dynamic": True}}
VECTOR = {"fields": [{"type": "vector", "path": "embedding", "numDimensions": 3, "similarity": "cosine"}]}
DEFAULT = {"name": "default", "id": "65e0fc6a974415ab2fc00010"}
WORD = {"name": "words", "id": "65e0fc6a974415ab2fc00011"}
NEAR = {"name": "near", "id": "65e0fc6a974415ab2fc00012"}
LISTED = [{**WORD, "definition": TEXT, "status": "ACTIVE"},
          {**NEAR, "definition": VECTOR, "status": "INITIAL-SYNC"}]


@dataclass(frozen=True)
class Exchange(Step):
    # Each pair describes a request expected from mongod and a fixed reply.
    # The empty tuple explicitly forbids a remote call.
    peer: tuple = ()


def call(db, rule, cmd, expect, *responses):
    return Exchange((*WIRE, "searchpeer." + rule), {**cmd, "$db": db}, expect, peer=responses)


def seed(db):
    row = Contains({"name": COLL, "type": "collection",
                    "info": Contains({"uuid": Bind(UUID.name, UUID.kind)})})
    yield call(db, "identity", {"create": COLL}, ok())
    yield call(db, "identity", {"listCollections": 1, "filter": {"name": COLL}},
               cursor([row], db + ".$cmd.listCollections"))


def management(db, original, result):
    request = Contains({"manageSearchIndex": COLL, "collectionUUID": UUID,
                        "userCommand": Contains(original), "$db": db})
    return request, {"ok": 1.0, **result}


def create():
    db = "search_peer_create"
    steps = list(seed(db))
    word = {"name": WORD["name"], "definition": TEXT, "type": "search"}
    near = {"name": NEAR["name"], "definition": VECTOR, "type": "vectorSearch"}
    for models, created in (([{"definition": TEXT}], [DEFAULT]), ([word, near], [WORD, NEAR])):
        cmd = {"createSearchIndexes": COLL, "indexes": models}
        receipt = {"indexesCreated": created}
        steps.append(call(db, "create", cmd, ok(**receipt), management(db, cmd, receipt)))
    invalid = {"createSearchIndexes": COLL, "indexes": [{"type": "nonsenseIndex", "definition": TEXT}]}
    # The release suite deliberately chooses a synthetic error to test propagation.
    error = {"ok": 0.0, "code": 207, "codeName": "InvalidType", "errmsg": "rejected by test service"}
    failure = Contains({"ok": Number(0), "code": 207, "errmsg": Kind.NONEMPTY}, ("indexesCreated",))
    steps.append(call(db, "error", invalid, failure, management(db, invalid, error)))
    return History(db, tuple(steps), PROFILE)


def definitions():
    """Check the complete forwarded definition on the same inputs as the unavailable profile."""
    db = "search_peer_definitions"
    steps = list(seed(db))
    first = {"createSearchIndexes": COLL, "indexes": [{"name": "searchIndex01", "definition": TEXT}]}
    named = {}
    for cmd in (first, *search_indexes.definitions(COLL)):
        if "indexes" in cmd:
            created = []
            for model in cmd["indexes"]:
                name = model["name"]
                named[name] = f"{len(named) + 1:024x}"
                created.append({"name": name, "id": named[name]})
            receipt = {"indexesCreated": created}
            steps.append(call(db, "definitions", cmd, ok(**receipt), management(db, cmd, receipt)))
        else:
            index = named[cmd["name"]]
            for selector in ({"name": cmd["name"]}, {"id": index}):
                update = {"updateSearchIndex": COLL, **selector, "definition": cmd["definition"]}
                steps.append(call(db, "definitions", update, ok(), management(db, update, {})))
    return History(db, tuple(steps), PROFILE)


def modify():
    db = "search_peer_modify"
    steps = list(seed(db))
    for command in ("updateSearchIndex", "dropSearchIndex"):
        base = {command: COLL}
        if command == "updateSearchIndex":
            base["definition"] = {**TEXT, "storedSource": True}
        for field in ("name", "id"):
            cmd = {**base, field: WORD[field]}
            steps.append(call(db, "modify", cmd, ok(), management(db, cmd, {})))
        steps.append(call(db, "invalid", {**base, **WORD}, fail(72)))
        if command == "updateSearchIndex":
            steps.append(call(db, "invalid", base, fail(72)))
    return History(db, tuple(steps), PROFILE)


def listings():
    db = "search_peer_list"
    steps = list(seed(db))
    ns = db + "." + COLL

    def aggregate(selector):
        return {"aggregate": COLL, "pipeline": [{"$listSearchIndexes": selector}], "cursor": {"batchSize": 1}}

    steps.append(call(db, "invalid", aggregate(WORD), fail(72)))
    cases = (({}, LISTED), ({"name": WORD["name"]}, LISTED[:1]),
             ({"id": NEAR["id"]}, LISTED[1:]), ({"name": "absent"}, []))
    for index, (selector, rows) in enumerate(cases):
        result = {"cursor": {"id": Long(0), "ns": ns, "firstBatch": rows}}
        peer = management(db, {"$listSearchIndexes": selector}, result)
        initial = cursor(rows, ns)
        handle = Ref("page" + str(index), Kind.LIVE_CURSOR)
        if rows:
            initial = ok(cursor=Contains({"id": Bind(handle.name, handle.kind), "ns": ns, "firstBatch": rows[:1]}))
        steps.append(call(db, "list", aggregate(selector), initial, peer))
        if rows:
            more = {"getMore": handle, "collection": COLL}
            final = ok(cursor=Contains({"id": Long(0), "ns": ns, "nextBatch": rows[1:]}))
            steps.append(call(db, "list", more, final))
    return History(db, tuple(steps), PROFILE)


def errors():
    db = "search_peer_error"
    steps = list(seed(db))
    remote = {"ok": 0.0, "code": 207, "codeName": "InvalidUUID", "errmsg": "collection UUID rejected"}
    for cmd in ({"createSearchIndexes": COLL, "indexes": [{"definition": TEXT}]},
                {"updateSearchIndex": COLL, "id": WORD["id"], "definition": TEXT},
                {"dropSearchIndex": COLL, "name": NEAR["name"]}):
        failure = Contains({**remote, "ok": Number(0)}, ("indexesCreated",))
        steps.append(call(db, "propagate", cmd, failure, management(db, cmd, remote)))
    large = {"ok": 0.0, "code": 396, "codeName": "IndexInformationTooLarge", "errmsg": "too many index details"}
    stage = {"$listSearchIndexes": {"id": WORD["id"]}}
    for result in (remote, large):
        cmd = {"aggregate": COLL, "pipeline": [stage], "cursor": {}}
        failure = Contains({"ok": Number(0), "code": result["code"],
                            "errmsg": TextIncludes((result["errmsg"],))}, ("cursor",))
        steps.append(call(db, "propagate", cmd, failure, management(db, stage, result)))
    return History(db, tuple(steps), PROFILE)


DOCS = [{"_id": 1, "title": "red clay", "color": "red"},
        {"_id": 2, "title": "green shale", "color": "green"},
        {"_id": 3, "title": "red sandstone", "color": "red"}]
QUERY = {"index": "words", "text": {"query": "red", "path": "title"}}
HITS = [{"_id": 3, "$searchScore": 0.95}, {"_id": 1, "$searchScore": 0.5}]
META = {"count": {"lowerBound": Long(2)}}
NEAREST = {"path": "embedding", "queryVector": [0.0, 0.5, 0.75], "limit": 1}
SCORED = [{"_id": 3, "$vectorSearchScore": 0.875}, {"_id": 1, "$vectorSearchScore": 0.25}]


def indexed(db):
    yield from seed(db)
    yield call(db, "seed", {"insert": COLL, "documents": DOCS}, ok(n=len(DOCS)))


def batch(db, rows, handle=0, **extra):
    return {"ok": 1.0, "cursor": {"id": Long(handle), "ns": db + "." + COLL, "nextBatch": rows}, **extra}


def text_request(db, query):
    return Contains({"search": COLL, "collectionUUID": UUID, "query": query, "$db": db})


def pipeline(db, rule, stages, rows, *responses):
    cmd = {"aggregate": COLL, "pipeline": stages, "cursor": {}}
    return call(db, rule, cmd, cursor(rows, db + "." + COLL), *responses)


def text():
    db = "search_peer_text"
    steps = list(indexed(db))
    request = text_request(db, QUERY)
    first = {"$search": QUERY}
    getmore = Contains({"getMore": Long(117), "collection": COLL, "$db": db})
    # An opaque remote handle must be consumed internally. Client
    # results come from the collection in remote order, without scores.
    steps.append(pipeline(db, "query", [first], [DOCS[2], DOCS[0]],
                          (request, batch(db, HITS[:1], 117)), (getmore, batch(db, HITS[1:]))))
    projection = {"_id": 1, "title": 1, "score": {"$meta": "searchScore"}, "meta": "$$SEARCH_META"}
    rows = [{"_id": 3, "title": "red sandstone", "score": 0.95, "meta": META},
            {"_id": 1, "title": "red clay", "score": 0.5, "meta": META}]
    reply = batch(db, HITS, vars={"SEARCH_META": META})
    steps.append(pipeline(db, "metadata", [first, {"$project": projection}], rows, (request, reply)))
    steps.append(pipeline(db, "summary", [{"$searchMeta": QUERY}], [META], (request, reply)))
    empty = batch(db, [], vars={"SEARCH_META": META})
    steps.append(pipeline(db, "summary", [{"$searchMeta": QUERY}], [META], (request, empty)))
    omitted = {"$project": {"_id": 1, "meta": "$SEARCH_META"}}
    steps.append(pipeline(db, "metadata", [first, omitted], [{"_id": 3}, {"_id": 1}],
                          (request, batch(db, HITS))))
    error = {"ok": 0.0, "code": 1, "codeName": "InternalError", "errmsg": "search unavailable"}
    cmd = {"aggregate": COLL, "pipeline": [first], "cursor": {}}
    steps.append(call(db, "query_error", cmd, fail(1), (request, error)))
    return History(db, tuple(steps), PROFILE)


def annotations():
    db = "search_peer_annotations"
    steps = list(indexed(db))
    first = {"$search": QUERY}
    request = text_request(db, QUERY)
    details = {"value": 0.95, "description": "simulated score", "details": []}
    hit = {**HITS[0], "$searchHighlights": ["red"], "$searchScoreDetails": details}
    project = {"title": 1, "highlights": {"$meta": "searchHighlights"}, "info": {"$meta": "searchScoreDetails"}}
    expected = [{"_id": 3, "title": "red sandstone", "highlights": ["red"], "info": details}]
    steps.append(pipeline(db, "highlights", [first, {"$project": project}], expected, (request, batch(db, [hit]))))
    with_token = Contains({**request.fields, "cursorOptions": Contains({"requiresSearchSequenceToken": True})})
    tokens = [{**HITS[0], "$searchSequenceToken": "YWJj"}, {**HITS[1], "$searchSequenceToken": "ZGVm"}]
    position = {"$project": {"_id": 1, "next": {"$meta": "searchSequenceToken"}}}
    rows = [{"_id": 3, "next": "YWJj"}, {"_id": 1, "next": "ZGVm"}]
    steps.append(pipeline(db, "token", [first, position], rows, (with_token, batch(db, tokens))))
    return History(db, tuple(steps), PROFILE)


def stored():
    db = "search_peer_stored"
    query = {**QUERY, "returnStoredSource": True}
    saved = [{"$searchScore": 0.875, "storedSource": {"_id": 1, "title": "archived", "old": True}},
             {"$searchScore": 0.5, "storedSource": {"title": "anonymous"}},
             {"$searchScore": 0.125, "storedSource": {}}]
    stages = [{"$search": query}, {"$project": {"title": 1, "old": 1, "score": {"$meta": "searchScore"}}}]
    expected = [{"_id": 1, "title": "archived", "old": True, "score": 0.875},
                {"title": "anonymous", "score": 0.5}, {"score": 0.125}]
    operation = pipeline(db, "stored", stages, expected, (text_request(db, query), batch(db, saved)))
    return History(db, (*indexed(db), operation), PROFILE)


def vector():
    db = "search_peer_vector"
    steps = list(indexed(db))
    full = {**NEAREST, "index": "near", "numCandidates": 50, "filter": {"color": "red"}}
    simple = {"$vectorSearch": NEAREST}
    expected = [{"title": "red sandstone", "score": 0.875}]
    project = {"$project": {"_id": 0, "title": 1, "score": {"$meta": "vectorSearchScore"}}}

    def remote(query):
        request = {"vectorSearch": COLL, "collectionUUID": UUID, "$db": db, **query}
        return Contains(request), batch(db, SCORED)

    steps.append(pipeline(db, "vector", [{"$vectorSearch": full}], [DOCS[2]], remote(full)))
    stages = [simple, project]
    steps.append(pipeline(db, "score", stages, expected, remote(NEAREST)))
    union = {"$unionWith": {"coll": COLL, "pipeline": stages}}
    stages = [{"$match": {"_id": 2}}, union, {"$sort": {"title": 1}}]
    steps.append(pipeline(db, "union", stages, [DOCS[1], *expected], remote(NEAREST)))
    return History(db, tuple(steps), PROFILE)


def invalid():
    db = "search_peer_rejected"
    steps = list(indexed(db))
    vector_stage = {"$vectorSearch": NEAREST}
    text_stage = {"$search": QUERY}
    for stages, code in (([{"$match": {}}, vector_stage], 40602), ([{"$match": {}}, text_stage], 40602),
                         ([text_stage, vector_stage], 40602), ([vector_stage, text_stage], 40602),
                         ([{"$vectorSearch": {**NEAREST, "limit": -1}}], 7912700),
                         ([{"$lookup": {"from": COLL, "pipeline": [vector_stage], "as": "joined"}}], 51047),
                         ([{"$facet": {"part": [vector_stage]}}], 40600),
                         ([vector_stage, {"$project": {"meta": "$$SEARCH_META"}}], 6347902)):
        command = {"aggregate": COLL, "pipeline": stages, "cursor": {}}
        steps.append(call(db, "placement", command, fail(code)))
    # The manual uses an expression directive on the vector stage page.
    # Keep a distinct expression-position probe for that declaration.
    for stage, code in expressions():
        command = {"aggregate": COLL, "pipeline": [stage], "cursor": {}}
        steps.append(call(db, "expression", command, fail(code)))
    return History(db, tuple(steps), PROFILE)


def expressions():
    value = {"$vectorSearch": NEAREST}
    yield {"$project": {"score": value}}, 31325
    yield {"$group": {"_id": value}}, 168


def clients():
    for stage, code in expressions():
        c = Client("vector_role_" + str(code))
        c.insert([DOCS[0]])
        command = {"aggregate": c.collection, "cursor": {}, "pipeline": [stage]}
        error = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
        c.call("aggregate", {"pipeline": [stage], "opts": {}}, ("client.search_expression",), [command],
               absent=("batchSize",), success=False, error=error, rows=[])
        c.find({}, sort={"_id": 1})
        yield c.finish()


def histories():
    yield create()
    yield definitions()
    yield modify()
    yield listings()
    yield errors()
    yield text()
    yield annotations()
    yield stored()
    yield vector()
    yield invalid()
