"""Parent ownership, child transactions and routed recovery on private sessions."""

from . import replica, routing, sessions
from .terms import Bind, Contains, History, Kind, Long, Number, Ref, Step, fail, ok

SUITE = "child-sessions"
COLL = "records"
SID = Ref("parent", Kind.UUID)
PARENT = {"id": SID, "uid": sessions.ANONYMOUS}
CHILD = {"txnUUID": sessions.UNUSED}
BOTH = {"txnNumber": Long(35), **CHILD}
NUMBER = {"txnNumber": Long(35)}
DOC = {"_id": 1}


def start():
    return routing.admin("session.start", {"startSession": 1},
                         ok(id=Contains({"id": Bind(SID.name, SID.kind)}), timeoutMinutes=Number(30)))


def local(db, rule, command, expect):
    return Step((*routing.WIRE, rule), {**command, "$db": db}, expect)


def read(db, visible):
    cursor = Contains({"ns": db + "." + COLL, "id": Long(0), "firstBatch": [DOC] if visible else []})
    return local(db, "find.read", {"find": COLL}, ok(cursor=cursor))


def end():
    return routing.admin("session.end", {"endSessions": [{"id": SID}]}, ok())


def controls():
    for command in ("refreshSessions", "endSessions", "killSessions", sessions.PATTERNS):
        for name, ext in (("owner", {}), ("uuid", CHILD), ("pair", BOTH), ("number", NUMBER)):
            if command == sessions.PATTERNS and ext == NUMBER:
                # The pattern embeds a full server identifier, not a client conversion.
                continue
            label = "session_select_" + command.lower() + "_" + name
            target = {**PARENT, **ext}
            values = [{"lsid": target}] if command == sessions.PATTERNS else [target]
            if not ext:
                expected, rule = ok(), "owner"
            elif ext == NUMBER:
                expected, rule = fail(72), "number"
            elif command == "refreshSessions":
                expected, rule = ok(), "refresh"
            else:
                expected, rule = fail(72), "selector"
            step = routing.admin("child." + rule, {command: values}, expected)
            cleanup = () if not ext and command == "endSessions" else (end(),)
            yield History(label, (start(), step, *cleanup), "replica")


def outside(name, extra, *, retry=False):
    db = "child_outside_" + name
    body = {"insert": COLL, "documents": [DOC], "lsid": {"id": SID, **extra}}
    if retry or extra == NUMBER:
        body.update(txnNumber=Long(0))
    if extra == NUMBER:
        body.update(autocommit=False, startTransaction=True)
    step = local(db, "child.number" if extra == NUMBER else "child.outside", body, fail(72))
    return History(db, (start(), step, read(db, False), end()), replica.ROUTER)


def transaction(label, ext, action):
    db = "child_" + label + "_" + action
    steps = [start(), local(db, "child.fixture", {"create": COLL}, ok())]
    # Keep the outer transaction number separate from the optional retryable parent number.
    lsid = {**PARENT, **ext}
    fields = {"lsid": lsid, "txnNumber": Long(0), "autocommit": False}
    body = {"insert": COLL, "documents": [DOC], **fields, "startTransaction": True}
    token = {"recoveryShardId": routing.SHARD}
    steps.append(local(db, "child.transaction", body, ok(n=1, recoveryToken=token)))
    if action == "parent":
        steps.append(routing.admin("child.interrupt", {"killSessions": [PARENT]}, ok()))
    if action == "child":
        steps.append(routing.admin("child.selector", {"killSessions": [lsid]}, fail(72)))
    finish = "abortTransaction" if action == "abort" else "commitTransaction"
    command = {finish: 1, **fields}
    if action == "parent":
        steps.append(routing.admin("child.interrupt", command, fail(251)))
    else:
        steps.append(routing.admin("child.finish", {**command, "recoveryToken": token}, ok()))
    steps.extend((read(db, action in ("commit", "child")), end()))
    return History(db, tuple(steps), replica.ROUTER)


def histories():
    yield from controls()
    yield outside("number", NUMBER)
    for label, ext in (("uuid", CHILD), ("pair", BOTH)):
        yield outside(label, ext)
        yield outside("retry_" + label, ext, retry=True)
        for action in ("commit", "abort", "parent", "child"):
            yield transaction(label, ext, action)
    for action in ("commit", "abort"):
        yield transaction("owner", {}, action)
