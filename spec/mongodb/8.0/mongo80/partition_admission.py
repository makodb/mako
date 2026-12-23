"""Manual migration admission on an isolated donor and one distinct recipient."""

from dataclasses import replace

from . import interval_moves, owners, partition_moves, partitions, placement, replica, router_options, routing
from .model import Model
from .terms import History, SourceReview, fail, ok, require


SUITE = "partition-admission"
GATE, DENY, THROTTLE = "manual.gate", "manual.deny", "manual.transfer"
CASES = ("find", "bounds", "slice", "neighbor", "scope", "restart")
EAST = owners.SHARD


def gate(t, allow):
    require(type(allow) is bool, "explicit migration permission")
    t.m.steps.append(routing.admin(GATE, {"setAllowMigrations": t.ns, "allowMigrations": allow}, ok()))


def other_collection(m):
    other = Model(m.name, "other", m.database)
    ns = m.database + "." + other.collection
    docs = [partitions.row(k) for k in (-7, 4)]
    other.issue({"insert": other.collection, "documents": docs})
    other.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    command = {"moveChunk": ns, "to": EAST, "find": {"_id": 4}, "_waitForDelete": True}
    other.steps.append(routing.admin("manual.scope", command, ok()))
    query = {"find": other.collection, "sort": {"_id": 1}, "$db": m.database}
    reply = placement.cursor(docs, ns)
    other.steps.append(owners.DataStep((*routing.WIRE, "manual.scope"), query, reply))
    other.issue({"find": other.collection, "sort": {"_id": 1}})
    read = other.steps[-1]
    other.steps[-1] = replace(read, rules=(*read.rules, "manual.scope"))
    m.steps.extend(other.finish().steps)


def guarded(kind):
    require(kind in CASES, "one disabled transfer")
    t = partition_moves.Transfer("right", name="admission_" + kind,
                                 distribute=kind in ("neighbor", "restart"))
    m = t.m
    if kind == "restart":
        t.move(-7)
    gate(t, False)
    if kind == "scope":
        other_collection(m)
    if kind == "restart":
        t.reopen()
    else:
        t.inspect()
    if kind == "slice":
        selected = interval_moves.command(t.ns, 1, 11)
        command = {k: v for k, v in selected.request.items() if k != "$db"}
    else:
        point = 20 if kind in ("neighbor", "restart") else 0
        selector = {"bounds": [{"_id": 0}, {"_id": 20}]} if kind == "bounds" else {"find": {"_id": point}}
        command = {"moveChunk": t.ns, "to": EAST, **selector, "_waitForDelete": True}
    m.steps.append(routing.admin(DENY, command, fail()))
    # An aborted copy is not an ownership change. Scan the routed collection
    # and verify every original cut before trying the identical request again.
    partitions.catalog(m, t.map)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    gate(t, True)
    if kind == "slice":
        interval_moves.selection(t.map, 1, 11)
        m.steps.append(replace(selected, rules=(*selected.rules, DENY)))
        partitions.catalog(m, t.map)
        interval_moves.observe(m, t.map)
    else:
        t.map.move(EAST, point=point)
        m.steps.append(routing.admin(DENY, command, ok()))
        t.inspect()
    return History(m.name, m.finish().steps, replica.SHARDS)


def throttle(w, enable, *, alias=False):
    require((type(w) is int and w in (1, 2) or w == "majority") and (enable is None or type(enable) is bool)
            and type(alias) is bool and (not alias or enable is not None), "one-member migration fixture")
    flag = "absent" if enable is None else int(enable)
    name = f"admission_throttle_{w}_{flag}" + ("_alias" if alias else "")
    t = partition_moves.Transfer("right", name=name, distribute=False)
    cmd = {"moveChunk": t.ns, "to": EAST, "find": {"_id": 4}, "_waitForDelete": True,
           "writeConcern": {"w": w}}
    if w == 2:
        cmd["writeConcern"]["wtimeout"] = 3000
    if enable is not None:
        cmd["secondaryThrottle" if alias else "_secondaryThrottle"] = enable
    impossible = enable is True and w == 2
    if impossible:
        rejected = fail()
        reply = replace(rejected, absent=("writeConcernError",))
    else:
        t.map.move(EAST, point=4)
        reply = ok()
    move = routing.admin(THROTTLE, cmd, reply)
    if not alias:
        public = ok() if router_options.valid_concern(enable, True) and w != 2 else fail()
        move = replace(move, review=SourceReview("manual.throttle", public))
    t.m.steps.append(move)
    t.inspect()
    return History(t.m.name, t.m.finish().steps, replica.SHARDS)


def histories():
    return [*(guarded(k) for k in CASES if k != "restart"),
            *(throttle(w, enable) for w in (1, "majority", 2) for enable in (False, True, None)),
            *(throttle(1, enable, alias=True) for enable in (False, True))]


def recovery():
    return guarded("restart")
