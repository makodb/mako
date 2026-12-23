"""MongoDB search integration with declared requests and simulated remote results.

The private service is a finite input to mongod. No indexing, ranking,
managed control plane or search daemon is assumed to have run.
"""

from dataclasses import dataclass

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


def histories():
    yield create()
    yield modify()
    yield listings()
    yield errors()
