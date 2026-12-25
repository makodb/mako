"""Collection defaults and an acknowledged transaction, prose test 1.0."""

from . import stable_client
from .terms import Bind, Contains, Kind, OrderedDocument, Ref, ok, require, same_pattern
from .transaction_client import TransactionClient


PREFIX = "driver-txn_collection_default_"
SUITE = "transaction-defaults"
WRITE = "client.transaction_collection_default"
ID = Ref("generatedInTxn", Kind.OBJECT_ID)


def history(majority):
    require(type(majority) is bool, "default transaction options or explicit majority")
    c = TransactionClient("collection_default_" + ("majority" if majority else "ordinary"), start=False)
    setup = {"create": c.collection}
    c.call("write_command_with_opts", {"command": setup}, ("client.write_command",), [setup], reply=ok())
    c.start()
    c.begin(w="majority" if majority else None)
    # Instantiate a fresh collection handle at insert time. The harness
    # reads back its default through the getter before making this call.
    doc = {"n": 1}
    sent = OrderedDocument({"_id": Bind(ID.name, ID.kind), **doc})
    args = {"document": doc, "collectionWriteConcern": {"w": 0}}
    c.call("insert_one", args, ("client.oid", WRITE),
           [{"insert": c.collection, "documents": [sent]}], acknowledged=False,
           reply=Contains({"insertedCount": 1, "insertedId": ID}, ("writeErrors", "writeConcernError")))
    c.complete(True)
    c.end()
    c.call("find_with_opts", {"filter": {}}, ("client.find", "client.oid", WRITE),
           [{"find": c.collection, "filter": {}}], rows=[{"_id": ID, **doc}])
    return next(stable_client.ordinary([c.finish()]))


def histories():
    return [history(False), history(True)]


def registered(plan):
    return any(plan.name == ref.name and same_pattern(plan, ref) for ref in histories())
