"""Disconnect one of two proxied sockets and observe cleanup from the ordinary port."""

from dataclasses import dataclass

from . import balanced, routing
from .commit_counts import counter
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Long, NamespaceIn, Number, OneOf, Ref, SourceReview, Step, ok, require


OPEN = "balance.open_cursor"
CLOSE = "balance.reap_cursor"
BEGIN = "balance.begin"
ABORT = "balance.post_abort"
COUNTS = "balance.aborted"
RETAIN = "balance.survivor"
ADMIN = NamespaceIn("admin")
EMPTY = cursor([], ADMIN)
ROWS = [{"_id": i} for i in range(3)]
HANDLES = (Ref("left", Kind.LIVE_CURSOR), Ref("right", Kind.LIVE_CURSOR))
SESSIONS = (Ref("owner", Kind.UUID), Ref("other", Kind.UUID))


@dataclass(frozen=True)
class Disconnect(Step):
    """Close the indicated application socket once, before the first observation."""

    drop_slot: int = 0


def seed(name):
    steps = [Step((*routing.WIRE, "insert.batch"),
                  {"insert": name, "documents": ROWS, "$db": "contract"}, ok(n=Number(3, True)))]
    for slot, identity in enumerate((Bind(balanced.FIRST.name, Kind.OBJECT_ID), balanced.FIRST)):
        steps.append(balanced.greeting(slot, identity, via="single"))
    return steps


def idle(index, *, transaction, disconnected=False):
    options = {"allUsers": True, "localOps": True, "idleCursors": True}
    if transaction:
        options["idleSessions"] = True
        session = SESSIONS[index]
        match = {"type": "idleSession", "lsid.id": session}
        row = {"type": "idleSession", "lsid": Contains({"id": session}),
               "transaction": Contains({"parameters": Contains({"txnNumber": Long(0)})})}
        rule = ABORT if disconnected else BEGIN
    else:
        tag = "balanced_cursor_" + str(index)
        match = {"type": "idleCursor", "cursor.originatingCommand.comment": tag}
        if disconnected:
            match = {"type": "idleCursor", "cursor.cursorId": HANDLES[index]}
        row = {"type": "idleCursor", "cursor": Contains({"cursorId": HANDLES[index]})}
        rule = CLOSE if disconnected else OPEN
    req = {"aggregate": 1, "pipeline": [{"$currentOp": options}, {"$match": match}],
           "cursor": {}, "$db": "admin"}
    seen = cursor([Contains(row)], ADMIN)
    if transaction and disconnected:
        # totalAborted is the release test's completion predicate. Compare
        # immediate removal from the session listing as a separate reading.
        return Step((*routing.WIRE, rule), req, OneOf((EMPTY, seen)),
                    review=SourceReview("balance.no_session", EMPTY))
    if disconnected:
        return Disconnect((*routing.WIRE, rule), req, EMPTY, pending=seen, drop_slot=index)
    return Step((*routing.WIRE, rule), req, seen, pending=EMPTY)


def cursors(index):
    require(type(index) is int and index in (0, 1), "registered cursor slot")
    name = "balanced_close_cursor"
    steps = seed(name)
    for slot, handle in enumerate(HANDLES):
        cmd = {"find": name, "sort": {"_id": 1}, "batchSize": 1, "comment": "balanced_cursor_" + str(slot),
               "$db": "contract"}
        response = {"id": Bind(handle.name, handle.kind, fresh=True), "firstBatch": ROWS[:1],
                    "ns": "contract." + name}
        steps.append(balanced.Socket((*routing.WIRE, OPEN), cmd, ok(cursor=Contains(response)), slot=slot))
        steps.append(idle(slot, transaction=False))
    keep = 1 - index
    steps.extend((idle(index, transaction=False, disconnected=True), idle(keep, transaction=False)))
    more = {"getMore": HANDLES[keep], "collection": name, "$db": "contract"}
    drained = ok(cursor=Contains({"id": Long(0), "nextBatch": ROWS[1:], "ns": "contract." + name}))
    steps.append(balanced.Socket((*routing.WIRE, RETAIN), more, drained, slot=keep))
    return History("balance_reap_cursor_" + str(index), tuple(steps), balanced.PROFILE)


def status(phase, index=None):
    require(phase in ("before", "ready", "after", "committed"), "transaction counter phase")

    require((index is None and phase != "after") or (type(index) is int and index in (0, 1)
            and phase == "after"), "one transaction disconnect")

    def state(aborted, committed, opened):
        counts = {k: counter(k, phase == "before", delta)
                  for k, delta in (("totalAborted", aborted), ("totalCommitted", committed), ("currentOpen", opened))}
        return ok(transactions=Contains(counts))

    req = {"serverStatus": 1, "$db": "admin"}
    if phase == "after":
        return Disconnect((*routing.WIRE, COUNTS), req, state(1, 0, 1), pending=state(0, 0, 2),
                          drop_slot=index)
    delta = int(phase == "committed")
    return Step((*routing.WIRE, COUNTS), req, state(delta, delta, 2 if phase == "ready" else 0))


def transactions(index, *, write=False):
    require(type(index) is int and index in (0, 1) and type(write) is bool, "registered transaction slot")
    name = "balanced_close_txn"
    steps = seed(name)
    steps.append(status("before"))
    for slot, session in enumerate(SESSIONS):
        steps.append(routing.admin("session.start", {"startSession": 1},
                                   ok(id=Contains({"id": Bind(session.name, session.kind, fresh=True)}))))
        if write:
            cmd = {"insert": name, "documents": [{"_id": 10 + slot}]}
            expected = ok(n=Number(1, True))
        else:
            cmd = {"find": name, "filter": ROWS[slot]}
            expected = cursor([ROWS[slot]], "contract." + name)
        cmd = {**cmd, "lsid": {"id": session}, "txnNumber": Long(0), "startTransaction": True,
               "autocommit": False, "$db": "contract"}
        steps.append(balanced.Socket((*routing.WIRE, BEGIN), cmd, expected, slot=slot))
        steps.append(idle(slot, transaction=True))
    keep = 1 - index
    steps.extend((status("ready"), status("after", index), idle(index, transaction=True, disconnected=True),
                  idle(keep, transaction=True)))
    cmd = {"commitTransaction": 1, "lsid": {"id": SESSIONS[keep]}, "txnNumber": Long(0),
           "autocommit": False, "$db": "admin"}
    steps.append(balanced.Socket((*routing.WIRE, RETAIN), cmd, ok(), slot=keep))
    steps.append(status("committed"))
    if write:
        outside = {"find": name, "filter": {}, "sort": {"_id": 1}, "$db": "contract"}
        committed = [*ROWS, {"_id": 10 + keep}]
        steps.append(Step((*routing.WIRE, "balance.visible"), outside, cursor(committed, "contract." + name)))
    mode = "write" if write else "read"
    return History(f"balance_abort_{mode}_{index}", tuple(steps), balanced.PROFILE)


def histories():
    return [plan for i in (0, 1) for plan in (cursors(i), transactions(i), transactions(i, write=True))]
