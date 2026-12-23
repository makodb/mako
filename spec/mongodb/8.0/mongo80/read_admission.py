"""Read concern on writes, transaction boundaries and visibility."""

from dataclasses import replace
from itertools import product

from . import child_sessions, replica, routing
from .placement import cursor
from .terms import Contains, History, Long, Number, OneOf, Step, fail, ok, require

SUITE = "read-admission"
WRITES = ("insert", "update", "delete", "findAndModify")
INSIDE = ("local", "majority", "snapshot")
ALL = (*INSIDE, "linearizable", "available")
DEFAULTS = (None, "local", "majority", "available")
COLL = "items"
SID = {"lsid": {"id": child_sessions.SID}}
GUARD = {"_id": 0, "v": 0}
MAJORITY = {"w": "majority"}


def choices():
    yield from product(WRITES, ("plain", "session"), ALL)
    yield from product(WRITES, ("first", "later"), INSIDE)


def tx(number):
    return {**SID, "txnNumber": Long(number), "autocommit": False}


def finish(number, *, commit, expect=None):
    name = "commitTransaction" if commit else "abortTransaction"
    return routing.admin("rc.finish", {name: 1, **tx(number), "writeConcern": MAJORITY},
                         ok() if expect is None else expect)


def wire(db, rule, request, expect):
    return Step((*routing.WIRE, rule), {**request, "$db": db}, expect)


def write(name, key):
    require(name in WRITES, "known single-row write")
    query = {"_id": key}
    before, after = {**query, "v": 0}, {**query, "v": 1}
    one = Number(1, True)
    change = {"$set": {"v": 1}}
    if name == "insert":
        return {"insert": COLL, "documents": [after]}, ok(n=one), [], [after]
    if name == "delete":
        return {"delete": COLL, "deletes": [{"q": query, "limit": 1}]}, ok(n=one), [before], []
    if name == "update":
        cmd = {"update": COLL, "updates": [{"q": query, "u": change}]}
        return cmd, ok(n=one, nModified=one), [before], [after]
    result = ok(value=before, lastErrorObject=Contains({"n": one, "updatedExisting": True}))
    return {"findAndModify": COLL, "query": query, "update": change}, result, [before], [after]


def scenario(db, key, name, mode, level):
    transaction = mode in ("first", "later")
    require((name, mode, level) in choices(), "one published admission cell")
    admitted = mode == "first" or not transaction and level == "local"
    extra = tx(key) if transaction else SID if mode == "session" else {}
    if mode == "first":
        extra = {**extra, "startTransaction": True}
    if mode == "later":
        guard, result, _, _ = write("findAndModify", 0)
        first = {**guard, **extra, "startTransaction": True}
        yield wire(db, "rc.guard", first, result)
    cmd, good, before, after = write(name, key)
    rule = "rc." + mode if transaction else "rc.outside"
    bad = replace(fail(72), absent=("writeErrors", "writeConcernError"))
    yield wire(db, rule, {**cmd, **extra, "readConcern": {"level": level}}, good if admitted else bad)
    if transaction:
        yield finish(key, commit=admitted)
    # The guard changes inside a transaction only. Every read is external.
    query = {"find": COLL, "filter": {"_id": {"$in": [0, key]}}, "sort": {"_id": 1},
             "readConcern": {"level": "local"}}
    rows = [GUARD, *(after if admitted else before)]
    yield wire(db, "rc.effect", query, cursor(rows, db + "." + COLL))


def default(level):
    if level is not None:
        setting = {"level": level}
        cmd = {"setDefaultRWConcern": 1, "defaultReadConcern": setting, "writeConcern": MAJORITY}
        yield routing.admin("rc.default", cmd, ok(defaultReadConcern=Contains(setting)))
    reply = ok(defaultReadConcern=Contains({"level": level or "local"}),
               defaultReadConcernSource="global" if level else "implicit")
    yield routing.admin("rc.default", {"getDefaultRWConcern": 1}, reply)


def writes(level, direct):
    require(level in DEFAULTS and type(direct) is bool, "known read concern environment")
    name = "rc_write_" + ("shard_" if direct else "router_") + (level or "implicit")
    db = "route_" + name
    steps = [routing.enable(db, routing.SHARD), *default(level)]
    # The initial routed insert selects the database and creates the collection
    # before any transaction. One distinct key per cell prevents cross-talk.
    initial = [GUARD] + [{"_id": i, "v": 0} for i, (cmd, _, _) in enumerate(choices(), 1) if cmd != "insert"]
    seed = {"insert": COLL, "documents": initial, "writeConcern": MAJORITY}
    steps.append(wire(db, "rc.seed", seed, ok(n=Number(len(initial), True))))
    body = [child_sessions.start()]
    for i, args in enumerate(choices(), 1):
        body.extend(scenario(db, i, *args))
    body.append(child_sessions.end())
    steps.extend(replace(s, on_member=direct) for s in body)
    return History(name, tuple(steps), replica.ROUTER)


def isolation(profile):
    name = "rc_isolation_" + profile
    db = "route_" + name
    ns = db + "." + COLL
    steps = [wire(db, "rc.isolation", {"create": COLL, "writeConcern": MAJORITY}, ok()), child_sessions.start()]
    for i, concern in enumerate((None, {}, *({"level": level} for level in INSIDE)), 1):
        row = {"_id": i}
        query = {"find": COLL, "filter": row}
        start = {**query, **tx(i), "startTransaction": True}
        if concern is not None:
            start["readConcern"] = concern
        fresh = {"insert": COLL, "documents": [row], "writeConcern": MAJORITY}
        steps.extend((wire(db, "rc.isolation", start, cursor([], ns)),
                      wire(db, "rc.isolation", fresh, ok(n=1)),
                      wire(db, "rc.isolation", {**query, **tx(i)}, cursor([], ns)),
                      finish(i, commit=True),
                      wire(db, "rc.isolation", query, cursor([row], ns))))
    rows = [{"_id": i} for i in range(1, 6)]
    request = {"find": COLL, "sort": {"_id": 1}}
    for number, level in enumerate(("available", "linearizable", "bad"), 6):
        read = {**request, **tx(number)}
        invalid = {**read, "startTransaction": True, "readConcern": {"level": level}}
        result = fail(72) if level != "bad" else OneOf((fail(9), fail(2)))
        steps.extend((wire(db, "rc.invalid", invalid, result), wire(db, "rc.invalid", read, fail(251)),
                      finish(number, commit=False, expect=fail(251))))
    for number, level in enumerate(("snapshot", "majority"), 9):
        read = {**request, **tx(number), "readConcern": {"level": level}}
        steps.extend((wire(db, "rc.repeat", {**read, "startTransaction": True}, cursor(rows, ns)),
                      wire(db, "rc.repeat", read, fail(72)), finish(number, commit=True)))
    steps.append(child_sessions.end())
    return History(name, tuple(steps), profile)


def histories():
    for level, direct in product(DEFAULTS, (True, False)):
        yield writes(level, direct)
    for profile in ("replica", replica.ROUTER):
        yield isolation(profile)
