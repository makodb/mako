"""CRUD prose tests 7 and 8. Two large upsert identifiers need a getMore."""

from . import bulk_counts, transaction_client
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Long, Number, Ref, RepeatedText, ok

CURSOR = "client.bulk_pages"
SESSION = "client.bulk_pages_session"
READ = "client.bulk_pages_stored"
KEYS = tuple(RepeatedText(letter, 8 * 1024 * 1024) for letter in "ab")
LIVE = "writeCursor"


def upsert(key):
    return {"filter": {"_id": key}, "upsert": True, "update": {"$set": {"x": 1}}}


def entry(index):
    return Contains({"ok": Number(1), "idx": index, "n": 1, "nModified": 0,
                     "upserted": {"_id": KEYS[index]}}, ("code", "errmsg"))


def result():
    rows = {str(i): {"matchedCount": Long(1), "modifiedCount": Long(0), "upsertedId": key}
            for i, key in enumerate(KEYS)}
    return {"insertedCount": Long(0), "upsertedCount": Long(2), "matchedCount": Long(0),
            "modifiedCount": Long(0), "deletedCount": Long(0), "insertResults": {},
            "updateResults": rows, "deleteResults": {}}


def replies():
    first = Contains({"ns": "admin.$cmd.bulkWrite", "id": Bind(LIVE, Kind.LIVE_CURSOR),
                      "firstBatch": [entry(0)]})
    end = Contains({"ns": "admin.$cmd.bulkWrite", "id": Long(0), "nextBatch": [entry(1)]})
    summary = ok(cursor=first, nInserted=0, nUpserted=2, nMatched=0, nModified=0, nDeleted=0, nErrors=0)
    return [{"name": "bulkWrite", "reply": summary}, {"name": "getMore", "reply": ok(cursor=end)}]


def bulk(coll, txn=None):
    ns = "contract." + coll
    models = [{"updateOne": {"namespace": ns, **upsert(key)}} for key in KEYS]
    request = {"api": "mongoc_bulkwrite_execute", "models": models, "verboseResults": True,
               "observeServerReplies": True}
    ops = [{"update": 0, "multi": False, "filter": {"_id": key}, "upsert": True,
            "updateMods": {"$set": {"x": 1}}} for key in KEYS]
    start = {"bulkWrite": 1, "ordered": True, "errorsOnly": False,
             "ops": ops, "nsInfo": [{"ns": ns}]}
    more = {"getMore": Ref(LIVE, Kind.LIVE_CURSOR), "collection": "$cmd.bulkWrite"}
    rules = ["client.monitor", "client.bulk_verbose", CURSOR]
    if txn is not None:
        rules.append(SESSION)
        request["useSession"] = True
        start.update(txn._fields(), startTransaction=True)
        more.update(txn._fields())
    events = [{"name": "bulkWrite", "database": "admin",
               "command": Contains(start, ("writeConcern", "readConcern"))},
              {"name": "getMore", "database": "admin",
               "command": Contains(more, ("writeConcern", "readConcern", "startTransaction"))}]
    expect = Contains({"serverReplies": replies(), "events": events, "success": True, "result": result()},
                      ("exception", "error"))
    return Call(tuple(rules), "bulkWrite", request, expect)


def read(coll, stored):
    for key in KEYS:
        cmd = {"count": coll, "query": {"_id": key, "x": 1}}
        yield bulk_counts.command(READ, "contract", cmd, ok(n=Number(int(stored), True)))


def clients():
    coll = "bulk_pages"
    yield ClientHistory("driver-" + coll, (bulk_counts.hello(), bulk(coll), *read(coll, True)))
    for commit in (True, False):
        c = transaction_client.TransactionClient("bulk_pages_" + ("commit" if commit else "abort"), start=False)
        c.calls.append(bulk_counts.hello())
        c.start(causalConsistency=False)
        c.begin()
        c.calls.append(bulk(c.collection, c))
        c.state, c.empty = transaction_client.State.IN_PROGRESS, False
        c.inspect()
        c.complete(commit)
        c.inspect()
        c.end()
        c.calls.extend(read(c.collection, commit))
        yield c.finish()


def registered(plan):
    from . import stable_client
    from .terms import same_pattern
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
