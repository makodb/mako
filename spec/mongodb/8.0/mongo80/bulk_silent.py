"""The size check retained by libmongoc after removal of CRUD prose case 10."""

from . import bulk_counts, bulk_payload, stable_client
from .client import Call, Client, ClientHistory
from .terms import (Contains, Number, RepeatedText, TextIncludes, ok, require, same_pattern)

PREFIX = "driver-bulk-silent-"
REFUSE = "client.bulk_silent_limit"
ALLOW = "client.bulk_silent_equal"
STORED = "client.bulk_silent_effect"
BSON = bulk_payload.BSON


def vector(mode, boundary):
    """Return the input row and effective BSON size including a generated key."""
    require(mode in ("generated", "supplied", "replace"), "tested insert or replacement")
    require(boundary in ("original", "equal", "over"), "tested document limit")
    # A single 'a' string costs 13 bytes plus its content. The _id element
    # costs 17 bytes for an ObjectId and 9 bytes for an int32.
    provided = mode != "generated" and boundary != "original"
    require(mode != "supplied" or provided, "the C prose insert omits _id")
    fixed = 13 + (9 if provided else 17 if mode == "generated" else 0)
    length = BSON if boundary == "original" else BSON - fixed + int(boundary == "over")
    row = {"_id": 9} if provided else {}
    row["a"] = RepeatedText("b", length)
    return row, fixed + length


def history(mode, boundary):
    row, size = vector(mode, boundary)
    coll = f"silent_{mode}_{boundary}"
    ns = "contract." + coll
    seed = {"_id": 9, "a": "seed"}
    steps = [bulk_counts.hello()]
    if mode == "replace":
        c = Client(coll)
        c.collection = coll
        c.insert([seed])
        steps.extend(c.calls)
        query = {} if boundary == "original" else {"_id": 9}
        model = {"replaceOne": {"namespace": ns, "filter": query, "replacement": row}}
        op = {"update": 0, "filter": query, "updateMods": row, "multi": False}
    else:
        steps.append(bulk_counts.command("client.bulk_precreate", "contract", {"create": coll}, ok()))
        model = {"insertOne": {"namespace": ns, "document": row}}
        op = bulk_payload.insert(0, row) if mode == "generated" else {"insert": 0, "document": row}
    req = {"api": "mongoc_bulkwrite_execute", "ordered": False, "writeConcern": {"w": 0}, "models": [model]}
    if size > BSON:
        msg = TextIncludes((f"of size: {size}", f"maxBsonObjectSize: {BSON}"))
        error = Contains({"topLevelError": True, "domain": "command", "invalidArgument": True,
                          "message": msg, "errorReply": {}, "writeErrors": {}, "writeConcernErrors": {}})
        expected = Contains({"success": False, "events": [], "exception": error}, ("error", "result"))
        steps.append(Call((REFUSE,), None, req, expected))
        query = seed if mode == "replace" else {}
        count = int(mode == "replace")
    else:
        body = {"bulkWrite": 1, "ops": [op], "nsInfo": [{"ns": ns}],
                "errorsOnly": True, "ordered": False, "writeConcern": {"w": 0}}
        event = {"name": "bulkWrite", "database": "admin", "command": Contains(body, ("lsid", "txnNumber"))}
        expected = Contains({"success": True, "events": [event]}, ("error", "exception", "result"))
        steps.append(Call((ALLOW, "client.monitor"), "bulkWrite", req, expected))
        query = {"$expr": {"$eq": [{"$strLenBytes": "$a"}, row["a"].size]}}
        count = 1
    steps.append(bulk_counts.command(STORED, "contract", {"count": coll, "query": query},
                                     ok(n=Number(count, True))))
    return ClientHistory(PREFIX + mode + "-" + boundary, tuple(steps))


def clients():
    for mode in ("generated", "replace"):
        yield history(mode, "original")
    for mode in ("generated", "supplied", "replace"):
        for boundary in ("equal", "over"):
            yield history(mode, boundary)


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
