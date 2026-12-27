"""Single-document transitions on either side of the same range map."""

from dataclasses import replace

from . import owners, partitions, replica
from .atomic_client import AtomicClient
from .model import Model
from .terms import History


def operations():
    for key, upsert in ((0, 3), (20, 41)):
        yield {"query": {"_id": {"$eq": key}}, "update": {"$inc": {"rank": 7}}}
        yield {"query": {"_id": key}, "update": {"$set": {"label": "owner"}},
               "new": True, "fields": {"label": 1, "_id": 0}}
        yield {"query": {"_id": key, "label": "old"}, "remove": True}
        yield {"query": {"_id": upsert}, "update": {"$set": {"label": "new", "rank": 1}},
               "upsert": True, "new": True}
        yield {"query": {"_id": upsert}, "update": {"_id": upsert, "rank": 2}, "new": True}
        yield {"query": {"_id": key}, "remove": True, "fields": {"rank": 1}}
        yield {"query": {"_id": key}, "remove": True}


def history():
    m = Model("atomic_owners", "items", "route_atomic")
    intervals = partitions.prepare(m, equality=False)
    for options in operations():
        m.issue({"findAndModify": m.collection, **options})
        step = m.steps[-1]
        m.steps[-1] = replace(step, rules=(*step.rules, "partition.atomic"))
        partitions.resident(m, intervals)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    partitions.catalog(m, intervals)
    return History(m.name, m.finish().steps, replica.SHARDS)


def client():
    c = AtomicClient("owner_images")
    db = "route_" + c.name
    calls = partitions.client_setup(c, db)
    for options in operations():
        args = {"filter": options["query"]}
        if options.get("remove"):
            method = "findOneAndDelete"
        elif "_id" in options["update"]:
            method = "findOneAndReplace"
            args["replacement"] = options["update"]
        else:
            method = "findOneAndUpdate"
            args["update"] = options["update"]
        if "fields" in options:
            args["projection"] = options["fields"]
        if options.get("upsert"):
            args["upsert"] = True
        if options.get("new"):
            args["returnDocument"] = "After"
        step = c.modify(method, args)
        c.calls[-1] = replace(step, rules=(*step.rules, "client.partition_atomic"))
    c.find({}, sort={"_id": 1})
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
