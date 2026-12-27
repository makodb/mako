"""The driver chooses an ObjectId before dispatch. Its value must survive the round trip."""

from . import collection_bulk as cb, descriptions, stable_client
from .client import Call, Client, ClientHistory, event
from .terms import Bind, Contains, Kind, Long, OrderedDocument, Ref, same_pattern

WRITE = "client.id_first"
READ = "client.id_stored"
MIXED = "client.id_mixed"
STORED = "client.id_mixed_stored"
DOC = {"z": "source", "a": 2}
ID = Ref("generatedId", Kind.OBJECT_ID)


def generated():
    return OrderedDocument({"_id": Bind(ID.name, ID.kind), **DOC})


def read(c):
    c.call("find_with_opts", {"filter": DOC}, ("client.find", READ),
           [{"find": c.collection, "filter": DOC}], rows=[{"_id": ID, **DOC}])


def single():
    c = Client("generated_one")
    c.call("insert_one", {"document": DOC}, ("client.oid", WRITE),
           [{"insert": c.collection, "documents": [generated()]}],
           reply=Contains({"insertedCount": 1, "insertedId": ID}))
    read(c)
    return c.finish()


def client_bulk():
    c = Client("generated_client")
    ns = "contract." + c.collection
    model = {"insertOne": {"namespace": ns, "document": DOC}}
    request = {"api": "mongoc_bulkwrite_execute", "models": [model], "verboseResults": True}
    cmd = {"bulkWrite": 1, "ordered": True, "errorsOnly": False, "nsInfo": [{"ns": ns}],
           "ops": [{"insert": 0, "document": generated()}]}
    sent = {"name": "bulkWrite", "database": "admin", "command": Contains(cmd)}
    result = {"insertedCount": Long(1), "matchedCount": Long(0), "modifiedCount": Long(0),
              "upsertedCount": Long(0), "deletedCount": Long(0), "insertResults": {"0": {"insertedId": ID}},
              "updateResults": {}, "deleteResults": {}}
    expected = Contains({"events": [sent], "success": True, "result": result}, ("error", "exception"))
    c.calls.append(Call((WRITE, "client.monitor", "client.bulk_verbose"), "bulkWrite", request, expected))
    read(c)
    return c.finish()


def collection(opts):
    b = cb.CollectionBulk("generated_opts" if opts else "generated_plain")
    b.append("insert", doc=DOC, opts={} if opts else None)
    sent = event({"insert": b.collection, "documents": [generated()], "ordered": True, "writeConcern": {"w": 1}},
                 ("txnNumber", "let"))
    reply = Contains({"nInserted": 1, "nMatched": 0, "nRemoved": 0, "nModified": 0, "nUpserted": 0,
                      "writeErrors": []}, ("writeConcernErrors", "upserted"))
    expected = Contains({"events": [sent], "server": descriptions.IDENTITY, "reply": reply},
                        ("code", "message", "error"))
    b.calls.append(Call((WRITE, "client.monitor", "client.collection_groups"), "insert",
                        {"api": cb.PREFIX + "execute"}, expected))
    b.record("get_server_id", "settings", value=descriptions.IDENTITY)
    b.record("destroy", "batch")
    reader = Client(b.name)
    read(reader)
    return ClientHistory("driver-" + b.name, (*b.calls, *reader.calls))


def many(ordered):
    c = Client("generated_many_" + ("ordered" if ordered else "unordered"))
    left = {"seq": 1, **DOC}
    middle = {"seq": 2, "_id": 12, **DOC}
    right = {"seq": 3, **DOC}
    first, last = Ref("leftId", Kind.OBJECT_ID), Ref("rightId", Kind.OBJECT_ID)

    def added(doc, ref):
        return OrderedDocument({"_id": Bind(ref.name, ref.kind, fresh=True), **doc})

    sent = [added(left, first), OrderedDocument(middle), added(right, last)]
    c.call("insert_many", {"documents": [left, middle, right], "opts": {"ordered": ordered}},
           ("client.batch", MIXED), [{"insert": c.collection, "ordered": ordered, "documents": sent}],
           reply=Contains({"insertedCount": 3}, ("writeErrors", "writeConcernErrors")))
    c.call("find_with_opts", {"filter": {}, "opts": {"sort": {"seq": 1}}}, ("client.find", STORED),
           [{"find": c.collection, "filter": {}, "sort": {"seq": 1}}],
           rows=[{"_id": first, **left}, middle, {"_id": last, **right}])
    return c.finish()


def histories():
    yield from stable_client.ordinary([single(), client_bulk(), collection(False), collection(True),
                                       many(True), many(False)])


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
