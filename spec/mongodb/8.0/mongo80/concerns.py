"""Standalone acknowledgments, read levels and driver option selection."""

from dataclasses import replace

from . import writes as effects
from .client import Client
from .histories import seed
from .model import Model
from .terms import Contains, Kind, require


def writes():
    for w, journal in ((0, None), (0, False), (1, None), (1, False)):
        name = f"writes_{w}_{journal}"
        m = Model("concern-" + name, name)
        c = m.collection
        concern = {"w": w}
        if journal is not None:
            concern.update(j=journal, wtimeout=2000)
        flags = 0 if w else 2

        def issue(command, sequence):
            m.issue({**command, "writeConcern": concern}, sequence=sequence, flags=flags)

        issue({"insert": c, "documents": [{"_id": 1}, {"_id": 2}]}, "documents")
        issue({"update": c, "updates": [{"q": {"_id": 1}, "u": {"$set": {"v": 3}}}]}, "updates")
        issue({"delete": c, "deletes": [{"q": {"_id": 2}, "limit": 1}]}, "deletes")
        m.issue({"find": c, "sort": {"_id": 1}})
        issue({"insert": c, "documents": [{"_id": 3}, {"_id": 1}, {"_id": 4}],
               "ordered": True}, "documents")
        m.issue({"find": c, "sort": {"_id": 1}})
        yield m.finish()


def reads():
    for level in ("local", "available"):
        m = Model("concern-reads-" + level, "reads_" + level)
        c = m.collection
        m.issue({"insert": c, "documents": seed()})
        for request in (
            {"find": c, "sort": {"_id": 1}, "batchSize": 2},
            {"aggregate": c, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {"batchSize": 2}},
            {"count": c, "query": {"group": 1}},
            {"distinct": c, "key": "group", "query": {"v": {"$gt": 10}}},
        ):
            handle = m.issue({**request, "readConcern": {"level": level}})
            while handle:
                handle = m.issue({"getMore": handle, "collection": c, "batchSize": 2})
        yield m.finish()


def select_level(call, inherited, explicit):
    require(call.command in ("find", "aggregate"), "ordinary read cursor required")
    for value in inherited, explicit:
        require(value in (None, "local", "available"), "unsharded standalone reads only")
    request = dict(call.request)
    if inherited:
        request["collectionReadConcern"] = inherited
    if explicit:
        request["opts"] = {**request["opts"], "readConcern": {"level": explicit}}
    chosen = explicit or inherited
    events = []
    for event in call.expect.fields["events"]:
        old = event["command"]
        if chosen and event["name"] != "getMore":
            cmd = Contains({**old.fields, "readConcern": {"level": chosen}}, old.absent)
        else:
            cmd = Contains(old.fields, (*old.absent, "readConcern"))
        events.append({**event, "command": cmd})
    expect = Contains({**call.expect.fields, "events": events}, call.expect.absent)
    return replace(call, request=request, expect=expect, rules=(*call.rules, "client.read_concern"))


def clients():
    c = Client("unacknowledged")
    wc = {"w": 0}
    opts = {"writeConcern": wc}

    def issue(api, args, request):
        command = next(iter(request))
        transition = {"insert": effects.insert, "update": effects.update, "delete": effects.delete}
        transition[command](c.data, request, set())
        event = {**request, **opts}
        if command in ("update", "delete"):
            key = command + "s"
            event[key] = [Contains(row) for row in request[key]]
        c.call(api, {**args, "opts": opts}, ("client.unack",), [event], reply={}, absent=("lsid",))

    for doc in ({"_id": 1}, {"_id": 2}, {"_id": 1, "v": 5}):
        issue("insert_one", {"document": doc}, {"insert": c.collection, "documents": [doc]})
    c.find({}, sort={"_id": 1})
    one = {"_id": 1}
    change = {"$set": {"v": 6}}
    issue("update_one", {"filter": one, "update": change},
          {"update": c.collection, "updates": [{"q": one, "u": change}]})
    issue("delete_one", {"filter": {"_id": 2}},
          {"delete": c.collection, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = Client("invalid_concern")
    for i, invalid in enumerate(({"w": 0, "j": True}, {"w": -1}, {"j": 1}, {"wtimeout": -1})):
        args = {"document": {"_id": i}, "opts": {"writeConcern": invalid}}
        c.call("insert_one", args, ("client.concern_invalid",), [], local_command="insert",
               success=False, error=Contains({"domain": "command", "invalidArgument": True,
                                              "message": Kind.NONEMPTY}))
    c.find({})
    yield c.finish()

    c = Client("read_concern")
    c.insert(seed(), many=True)
    for inherited, explicit in ((None, None), (None, "local"), ("available", None),
                                ("local", "available"), ("available", "local")):
        c.find({}, sort={"_id": 1}, batchSize=2)
        c.calls[-1] = select_level(c.calls[-1], inherited, explicit)
        c.aggregate([{"$sort": {"_id": 1}}], batchSize=2)
        c.calls[-1] = select_level(c.calls[-1], inherited, explicit)
    for invalid in ("local", {"level": 1}):
        args = {"filter": {}, "opts": {"readConcern": invalid}}
        c.call("find_with_opts", args, ("client.read_invalid",), [], local_command="find",
               success=False, rows=[], error=Contains({"domain": "command", "invalidArgument": True,
                                                       "message": Kind.NONEMPTY}))
    yield c.finish()
