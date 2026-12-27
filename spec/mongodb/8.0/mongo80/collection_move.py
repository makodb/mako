"""One unsharded collection moves independently of a second in the same DB."""

from dataclasses import replace

from . import owners, placement, redistribution, replica, routing
from .client import Client, simple_commands
from .model import Model
from .terms import Bind, Contains, History, Kind, Ref, Step, WallDelay, fail, ok


def owner(m, expected):
    body = {"aggregate": m.collection, "pipeline": [{"$collStats": {}}, {"$project": {"shard": 1}}],
            "cursor": {}, "$db": m.database}
    return Step((*routing.WIRE, "transfer.owner"), body,
                placement.cursor([{"shard": expected}], m.database + "." + m.collection))


def metadata(ns):
    request = {"find": "collections", "filter": {"_id": ns}, "projection": {"_id": 1}, "$db": "config"}
    return Step((*routing.WIRE, "transfer.metadata"), request,
                placement.cursor([{"_id": ns}], "config.collections"))


def active(ns):
    stage = {"$currentOp": {"allUsers": True, "localOps": True, "idleConnections": False}}
    operation = {"active": True, "op": "command", "type": "op"}
    query = {**operation, "command.moveCollection": ns, "secs_running": {"$gte": 1}}
    match = Contains({**operation, "command": Contains({"moveCollection": ns, "$db": "admin"}),
                      "secs_running": Kind.POSITIVE})
    observe = routing.admin("transfer.active", {"aggregate": 1, "pipeline": [stage, {"$match": query}],
                                               "cursor": {}}, placement.cursor([match]))
    return replace(observe, pending=placement.cursor([]))


def mutation(m, request, *, live=False):
    handle = m.issue(request)
    step = m.steps[-1]
    rule = "transfer.online" if live else "transfer.data"
    m.steps[-1] = replace(step, rules=(*step.rules, rule))
    return handle


def inspect(m, shard):
    m.steps.append(owner(m, shard))
    mutation(m, {"find": m.collection, "sort": {"_id": 1}})
    for step in owners.resident(m, shard):
        m.steps.append(replace(step, rules=(*routing.WIRE, "transfer.data")))


def move(*, cancel=False, restart=False, admission=False, before_move=None):
    from .admission import router_options
    if cancel and restart:
        raise ValueError("restart follows completed placement")
    name = "move_cancel" if cancel else "move_restart" if restart else "move_complete"
    if admission:
        if not cancel:
            raise ValueError("admission requires the private cancellation schedule")
        name = "admit_move"
    db = "route_" + name
    primary, select = owners.assignment(db, routing.SHARD)
    recipient = owners.SHARD
    m = Model(name, "items", db)
    other = Model(name, "control", db)
    ns = db + "." + m.collection
    m.steps.append(select)
    mutation(other, {"insert": other.collection, "documents": owners.items("fixed")})
    inspect(other, primary)
    m.steps.extend(other.steps)
    other.steps.clear()
    mutation(m, {"insert": m.collection, "documents": owners.items("donor")})
    inspect(m, primary)
    if before_move is not None:
        before_move(m, primary, recipient)
    if not cancel:
        before = Bind("startMove", Kind.WALL_TIME)
        delay = WallDelay(Ref(before.name, Kind.WALL_TIME), redistribution.FIVE_MINUTES_MS)
        m.steps.append(routing.admin("transfer.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=before)))
    command = {"moveCollection": ns, "toShard": recipient}
    if admission:
        m.steps.extend(router_options(command))
    start = len(m.steps)
    m.steps.append(active(ns))
    mutation(m, {"insert": m.collection, "documents": [{"_id": 8, "v": 80, "label": "live"}]}, live=True)
    mutation(m, {"update": m.collection, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 1}}}]}, live=True)
    mutation(m, {"delete": m.collection, "deletes": [{"q": {"_id": 5}, "limit": 1}]}, live=True)
    if cancel:
        stop = {"abortMoveCollection": ns}
        if admission:
            m.steps.extend(router_options(stop))
        m.steps.append(routing.admin("transfer.abort", stop, ok()))
        result = routing.admin("transfer.canceled", command, fail())
    else:
        result = routing.admin("transfer.submit", command, ok())
    m.steps.append(replace(result, start_before=len(m.steps) - start))
    if not cancel:
        m.steps.append(routing.admin("transfer.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=delay)))
        m.steps.append(metadata(ns))
    m.steps.append(owners.primary_row(db, primary))
    selected = primary if cancel else recipient
    inspect(m, selected)
    mutation(m, {"insert": m.collection, "documents": [{"_id": 8}]})
    mutation(m, {"update": m.collection, "updates": [{"q": {"_id": 8}, "u": {"$inc": {"v": 2}}}]})
    cursor = mutation(m, {"find": m.collection, "sort": {"_id": -1}, "batchSize": 4})
    mutation(m, {"getMore": cursor, "collection": m.collection, "batchSize": 4})
    inspect(m, selected)
    inspect(other, primary)
    m.steps.extend(other.finish().steps)
    if restart:
        m.steps.extend(owners.reopen())
        first = len(m.steps)
        m.steps.extend((metadata(ns), owners.primary_row(db, primary)))
        other.steps.clear()
        inspect(other, primary)
        m.steps.extend(other.finish().steps)
        inspect(m, recipient)
        m.steps[first:] = [replace(s, rules=(*s.rules, "transfer.restart")) for s in m.steps[first:]]
        first = len(m.steps)
        mutation(m, {"insert": m.collection, "documents": [{"_id": 9, "label": "recovered"}]})
        mutation(m, {"find": m.collection, "sort": {"_id": 1}})
        m.steps.extend(owners.resident(m, recipient))
        m.steps[first:] = [replace(s, rules=(*s.rules, "transfer.resume")) for s in m.steps[first:]]
    return History(m.name, m.finish().steps, replica.SHARDS)


def client():
    db = "route_client_move"
    primary, select = owners.assignment(db, routing.SHARD)
    c = Client("collection_move")
    target = Model(c.name, c.collection, db)
    c.insert(owners.items("initial"), many=True)
    calls = list(simple_commands("choose", "client.owners_assign", [select]).steps)
    calls.extend(owners.in_database(c.calls, db))
    c.calls.clear()
    command = {"moveCollection": db + "." + c.collection, "toShard": owners.SHARD}
    submit = routing.admin("transfer.submit", command, ok())
    calls.extend(simple_commands("move", "client.transfer",
                                [owner(target, primary), submit, owner(target, owners.SHARD)]).steps)
    c.find({}, sort={"_id": 1}, batchSize=3)
    c.update({"_id": 4}, {"$inc": {"v": -2}})
    c.delete({"_id": 7})
    c.count({"v": {"$gte": 38}})
    c.find({}, sort={"_id": -1})
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
