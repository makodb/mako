"""Partial accumulator wire states and the router-only aggregate options."""

from math import inf, nan

from . import replica
from .decimal128 import parse
from .placement import cursor
from .routing import WIRE, admin
from .terms import History, Long, Number, Step, fail, ok

SUITE = "split-aggregates"
FRAMEWORK = "internalQueryFrameworkControl"
ORIGIN = "fromMongos"
MERGE = "needsMerge"
BROADCAST = "$_isClusterQueryWithoutShardKeyCmd"
HYBRID = "$_isHybridSearch"
INTERNAL = {"readConcern": {}, "writeConcern": {}}
DOC = {"_id": 0, "x": 1}


def handshake():
    version = {"minWireVersion": 0, "maxWireVersion": 7}
    return admin("split.client", {"hello": 1, "internalClient": version},
                 ok(isWritablePrimary=True, maxWireVersion=Number(25, True)))


def vectors():
    # A double-double expansion stores the high component and its correction.
    high, decimal = float(2 ** 63), parse("1.0")
    prefix = [1, Long(1), Long(2 ** 63 - 1), 1e-14, decimal]
    yield prefix[:1], [16, 1., 0.]
    yield prefix[:2], [18, 2., 0.]
    yield prefix[:3], [18, high, 1.]
    yield prefix[:4], [1, high, 1.00000000000001]
    yield prefix, [1, high, 1.00000000000001, decimal]
    yield [float.fromhex("0x1.fffffffffffffp+1023")] * 2, [1, inf, nan]
    yield [decimal, 1.], [1, 1., 0., decimal]


def aggregate(db, coll, stages, opts, reply, rule):
    cmd = {"aggregate": coll, "pipeline": stages, "cursor": {}, **opts, "$db": db}
    return Step((*WIRE, "split." + rule), cmd, reply)


def partial(control):
    db = "partials_" + control.lower()
    steps = [handshake(),
             admin("split.mode", {"setParameter": 1, FRAMEWORK: control}, ok()),
             admin("split.mode", {"getParameter": 1, FRAMEWORK: 1}, ok(**{FRAMEWORK: control}))]
    for ordinal, (values, state) in enumerate(vectors()):
        coll = "vector" + str(ordinal)
        rows = [{"_id": i, "n": value} for i, value in enumerate(values)]
        insert = {"insert": coll, "documents": rows, "writeConcern": {}, "$db": db}
        steps.append(Step((*WIRE, "split.seed"), insert, ok(n=len(rows))))
        for op, expected in (("$sum", state), ("$avg", {"count": Long(len(rows)), "ps": state})):
            group = {"$group": {"_id": None, "o": {op: "$n"}}}
            reply = cursor([{"_id": None, "o": expected}], db + "." + coll)
            steps.append(aggregate(db, coll, [group], {ORIGIN: True, MERGE: True, **INTERNAL}, reply, op[1:]))
    return History(db, tuple(steps))


def router_options():
    yield "no_source", {MERGE: False}, 9
    yield "merge_no_source", {MERGE: True}, 9
    yield "plain", {ORIGIN: False}, None
    yield "local", {ORIGIN: False, MERGE: False}, None
    yield "external", {ORIGIN: True}, 2
    yield "forwarded", {ORIGIN: True, MERGE: True}, 2
    yield "incorrect", {ORIGIN: False, MERGE: True}, 51089
    yield "unkeyed", {BROADCAST: True}, 72
    yield "client", {ORIGIN: False, BROADCAST: True}, 72


def routed(label, options, code):
    db = "aggregate_options_" + label
    coll = "docs"
    insert = {"insert": coll, "documents": [DOC], "$db": db}
    seed = Step((*WIRE, "split.seed"), insert, ok(n=1))
    reply = fail(code) if code else cursor([DOC], db + "." + coll)
    step = aggregate(db, coll, [], options, reply, "router")
    return History(db, (seed, step), replica.ROUTER)


def forwarded(label, opts, code=None, *, view=False):
    db = "split_" + label
    coll = "readable" if view else "docs"
    insert = {"insert": "docs", "documents": [DOC], "writeConcern": {}, "$db": db}
    steps = [handshake(), Step((*WIRE, "split.seed"), insert, ok(n=1))]
    if view:
        cmd = {"create": coll, "viewOn": "docs", "pipeline": [], "writeConcern": {}, "$db": db}
        steps.append(Step((*WIRE, "split.view"), cmd, ok()))
    reply = fail(code) if code else cursor([DOC], db + "." + coll)
    options = {ORIGIN: True, **INTERNAL, **opts}
    stages = [{"$match": {"x": 1}}, {"$limit": 1}]
    steps.append(aggregate(db, coll, stages, options, reply, "forwarded"))
    return History(db, tuple(steps))


def histories():
    from .declared_booleans import before_last
    for control in ("forceClassicEngine", "trySbeEngine"):
        yield partial(control)
    for args in router_options():
        yield routed(*args)
    rule = "declaration.split_flags"
    broadcast = forwarded("broadcast", {BROADCAST: True, "stmtId": 3})
    steps = list(broadcast.steps)
    invalid = {**steps[-1].request, "stmtId": {}}
    steps.insert(-1, Step((*WIRE, "split.forwarded"), invalid, fail(14)))
    yield before_last(History(broadcast.name, tuple(steps), broadcast.profile), rule, BROADCAST)
    yield before_last(forwarded("ordinary", {BROADCAST: False, MERGE: False}), rule, ORIGIN, MERGE)
    yield before_last(forwarded("source", {HYBRID: True}), rule, HYBRID)
    yield forwarded("view", {HYBRID: True}, 166, view=True)
    yield forwarded("view_plain", {}, view=True)
    for i, key in enumerate((BROADCAST, "stmtId", HYBRID, MERGE)):
        yield forwarded("malformed_" + str(i), {key: {}}, 14)
