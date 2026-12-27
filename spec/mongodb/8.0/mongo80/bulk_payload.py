"""Prose cases 4 and 15. Same generated inserts with two acknowledgment modes."""

from dataclasses import replace

from . import bulk_counts, bulk_sizes, stable_client
from .client import Call, Client, ClientHistory
from .terms import (Bind, Contains, Kind, Long, OrderedDocument, RepeatedText, ok,
                    require, same_pattern)

PREFIX = "driver-bulk-payload-"
WRITE = "client.bulk_payload"
UNACK = "client.bulk_no_reply"
COUNT = "client.bulk_flush"
BSON = 16 * 1024 * 1024


def count(coll, n):
    """countDocuments on the same standalone connection after the final write."""
    c = Client(coll)
    c.collection = coll
    c.call("count_documents", {"filter": {}, "opts": {}}, ("client.count", COUNT),
           [{"aggregate": coll, "pipeline": [{"$match": {}}, {"$group": {"_id": 1, "n": {"$sum": 1}}}],
             "cursor": {}}], count=Long(n))
    return c.calls[0]


def insert(index, row, namespace=0):
    sent = OrderedDocument({"_id": Bind(f"payload{index}", Kind.OBJECT_ID), **row})
    return {"insert": namespace, "document": sent}


def history(ack):
    require(type(ack) is bool, "acknowledgment setting")
    suffix = "ack" if ack else "unack"
    coll = "bulk_payload_" + suffix
    ns = "contract." + coll
    row = {"a": RepeatedText("b", BSON - 500)}
    limit = bulk_sizes.LIMIT // BSON
    n = limit + 1
    item = {"insertOne": {"namespace": ns, "document": row}}
    req = {"api": "mongoc_bulkwrite_execute", "models": [item] * n,
           "observeOperation": True, "checkAcknowledged": True}
    if not ack:
        req.update(ordered=False, writeConcern={"w": 0})
    events = []
    for i in range(0, n, limit):
        ops = [insert(j, row) for j in range(i, min(n, i + limit))]
        event = bulk_counts.event(ns, ops, i == 0, ordered=ack)
        command = event["command"]
        if not ack:
            command = replace(command, fields={**command.fields, "writeConcern": {"w": 0}},
                              absent=("lsid", "txnNumber"))
        events.append({**event, "command": command})
    result = {"success": True, "acknowledged": ack, "events": events}
    if ack:
        result["result"] = {"insertedCount": Long(n), "matchedCount": Long(0), "modifiedCount": Long(0),
                            "upsertedCount": Long(0), "deletedCount": Long(0)}
    expect = Contains(result, ("error", "exception") + (() if ack else ("result",)))
    rules = (WRITE, "client.monitor", "client.bulk_counts" if ack else UNACK)
    call = Call(rules, "bulkWrite", req, expect)
    create = bulk_counts.command("client.bulk_precreate", "contract", {"create": coll}, ok())
    return ClientHistory(PREFIX + suffix, (bulk_counts.hello(), create, call, count(coll, n)))


def clients():
    yield history(True)
    yield history(False)


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
