"""Original item positions survive dispatch of one write command to multiple owners."""

from dataclasses import replace

from . import owners, partitions, replica, routing
from .client import Client, simple_commands
from .model import Model
from .terms import Bag, History, ok


def documents(ordered):
    first, second = (20, 0) if ordered is True else (0, 20)
    return [partitions.row(k) for k in (7, 22, first, -3, 16, second, 24)]


def errors(result, ordered):
    if ordered is not False:
        return result
    fields = result.fields
    return replace(result, fields={**fields, "writeErrors": Bag(fields["writeErrors"])})


def batch(m, rule, request, *, sequence=None):
    m.issue(request, sequence=sequence)
    step = m.steps[-1]
    result = errors(step.expect, request.get("ordered")) if step.command == "insert" else step.expect
    m.steps[-1] = replace(step, expect=result, rules=(*step.rules, rule))


def writes(ordered):
    label = "default" if ordered is None else "ordered" if ordered else "unordered"
    name = "mixed_" + label
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=False)
    request = {"insert": m.collection, "documents": documents(ordered)}
    if ordered is not None:
        request["ordered"] = ordered
    rule = "partition.unordered" if ordered is False else "partition.ordered"
    batch(m, rule, request, sequence=None if ordered is None else "documents")
    partitions.resident(m, intervals)
    updates = [
        {"q": {"_id": 7}, "u": {"$inc": {"rank": 3}}},
        {"q": {"_id": 42}, "u": {"$set": {"name": "new local"}}, "upsert": True},
        {"q": {"_id": 0}, "u": {"$set": {"rank": partitions.row(0)["rank"]}}},
        {"q": {"_id": -1}, "u": {"$inc": {"rank": 2}}},
        {"q": {"_id": 9}, "u": {"$set": {"name": "new recipient"}}, "upsert": True},
        {"q": {"_id": 31}, "u": {"$inc": {"rank": 1}}},
    ]
    batch(m, "partition.upserts", {"update": m.collection, "updates": updates},
          sequence="updates" if ordered is None else None)
    partitions.resident(m, intervals)
    deletes = [{"q": {"_id": key}, "limit": 1} for key in (20, 6, 10, 30, -7)]
    batch(m, "partition.deletes", {"delete": m.collection, "deletes": deletes},
          sequence="deletes" if ordered else None)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    partitions.resident(m, intervals)
    return History(name, m.finish().steps, replica.SHARDS)


def client(ordered):
    name = "mixed_client_" + ("ordered" if ordered else "unordered")
    db = "route_" + name
    c = Client(name)
    ns = db + "." + c.collection
    _, select = owners.assignment(db, routing.SHARD)
    calls = list(simple_commands("select", "client.owners_assign", [select]).steps)
    c.insert([partitions.row(k) for k in (-1, 0, 1, 20)], many=True)
    calls.extend(owners.in_database(c.calls, db))
    c.calls.clear()
    commands = [{"balancerStop": 1}, {"shardCollection": ns, "key": {"_id": 1}},
                {"split": ns, "middle": {"_id": 20}}, {"split": ns, "middle": {"_id": 0}},
                {"moveChunk": ns, "bounds": [{"_id": 0}, {"_id": 20}], "to": owners.SHARD,
                 "_waitForDelete": True}]
    setup = [routing.admin("client.partition", cmd, ok()) for cmd in commands]
    calls.extend(simple_commands("split", "client.partition", setup).steps)
    c.insert(documents(ordered), many=True, ordered=ordered)
    attempt = c.calls[-1]
    fields = attempt.expect.fields
    expected = replace(attempt.expect, fields={**fields, "reply": errors(fields["reply"], ordered)})
    c.calls[-1] = replace(attempt, expect=expected, rules=(*attempt.rules, "client.partition_batch"))
    c.find({}, sort={"_id": 1}, batchSize=4)
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))


def histories():
    return [writes(order) for order in (None, True, False)]


def clients():
    return [client(order) for order in (True, False)]
