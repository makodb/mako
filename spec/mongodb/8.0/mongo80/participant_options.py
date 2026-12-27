"""Optional transaction coordinator fields on the private cluster's sole member."""

from dataclasses import replace

from . import replica, sample_markers
from .child_sessions import COLL, DOC, SID, end, local, read, start
from .placement import cursor
from .routing import admin
from .terms import Bind, Contains, History, IfPresent, Kind, Long, Ref, fail, ok

SUITE = "participant-options"
CONTINUE = "startOrContinueTransaction"
COUNTER = "txnRetryCounter"
IDENTITY = {"lsid": {"id": SID}, "txnNumber": Long(1)}
BASE = {**IDENTITY, "autocommit": False}
SECOND = {"_id": 2}
STALE = Contains({**fail(356).fields, "codeName": "TxnRetryCounterTooOld", COUNTER: 1})
MAJORITY = {"w": "majority"}


def schedule(name, steps, *, profile=replica.ROUTER, member=True):
    if profile == replica.ROUTER and member:
        steps = [replace(s, on_member=s.command != "create") for s in steps]
    return History(name, tuple(steps), profile)


def begin(db):
    yield local(db, "participant.create", {"create": COLL, "writeConcern": MAJORITY}, ok())
    yield start()


def receipts(counter):
    for db, coll, key, field in (("config", "transactions", "_id.id", "txnNum"),
                                 ("local", "oplog.rs", "lsid.id", "txnNumber")):
        fields = {field: IDENTITY["txnNumber"]}
        if db == "config":
            fields["state"] = "committed"
        else:
            fields["op"] = "c"
        if counter:
            fields[COUNTER] = counter
        row = Contains(fields, () if counter else (COUNTER,))
        request = {"find": coll, "filter": {key: SID}}
        yield local(db, "participant.receipt", request, cursor([row], db + "." + coll))


def attempt(counter, commit):
    action = "commitTransaction" if commit else "abortTransaction"
    name = "participant_" + action.lower() + "_" + str(counter)
    steps = list(begin(name))
    first = {"insert": COLL, "documents": [DOC], **BASE, "startTransaction": True, COUNTER: counter}
    second = {"insert": COLL, "documents": [SECOND], **BASE, COUNTER: counter}
    finish = {action: 1, **BASE, COUNTER: counter, "writeConcern": MAJORITY}
    steps.append(local(name, "participant.attempt", first, ok(n=1)))
    if counter:
        steps.append(local(name, "participant.earlier", {**second, COUNTER: 0}, STALE))
    steps.append(local(name, "participant.attempt", second, ok(n=1)))
    steps.append(read(name, False))
    if counter:
        steps.append(admin("participant.earlier", {**finish, COUNTER: 0}, STALE))
    steps.append(admin("participant.resolve", finish, ok()))
    if commit:
        steps.extend(receipts(counter))
        if counter:
            steps.append(admin("participant.earlier", {**finish, COUNTER: 0}, STALE))
            steps.append(admin("participant.resolve", finish, ok()))
    rows = [DOC, SECOND] if commit else []
    steps.append(local(name, "participant.final", {"find": COLL, "sort": {"_id": 1}},
                       cursor(rows, name + "." + COLL)))
    steps.append(end())
    return schedule(name, steps)


def resume_cursor():
    name = "participant_more"
    ns = name + "." + COLL
    steps = list(begin(name))
    stamp = Ref("receipt", Kind.LOGICAL_TIME)
    handle = Ref("openBatch", Kind.LIVE_CURSOR)
    cmd = {"insert": COLL, "documents": [DOC], "writeConcern": MAJORITY}
    steps.append(local(name, "participant.time", cmd, ok(n=1, operationTime=Bind(stamp.name, stamp.kind))))
    read_concern = {"level": "majority", "afterClusterTime": stamp}
    start_agg = {"aggregate": COLL, "pipeline": [{"$match": DOC}], "cursor": {"batchSize": 0},
                 "stmtId": 0, **BASE, "startTransaction": True, "readConcern": read_concern}
    first = ok(cursor=Contains({"ns": ns, "id": Bind(handle.name, handle.kind), "firstBatch": []}))
    steps.append(local(name, "participant.more", start_agg, first))
    cmd = {"getMore": handle, "collection": COLL, "batchSize": 2, **BASE, CONTINUE: True,
           "readConcern": read_concern}
    last = ok(cursor=Contains({"ns": ns, "id": Long(0), "nextBatch": [DOC]}))
    steps.append(local(name, "participant.more", cmd, last))
    steps.append(admin("participant.resolve", {"commitTransaction": 1, **BASE}, ok()))
    steps.extend((read(name, True), end()))
    return schedule(name, steps)


def participant(coordinator):
    name = "participant_join_" + str(int(coordinator))
    steps = list(begin(name))
    options = {**BASE, CONTINUE: True, "readConcern": {"level": "majority"}}
    request = {"find": COLL, **options}
    for cmd in ({**request, "coordinator": coordinator}, request):
        steps.append(local(name, "participant.join", cmd, cursor([], name + "." + COLL)))
    steps.append(admin("participant.resolve", {"abortTransaction": 1, **BASE}, ok()))
    steps.extend((read(name, False), end()))
    return schedule(name, steps)


def rejected(label, fields, *, profile="replica", member=True):
    name = "participant_reject_" + label
    cmd = {"insert": COLL, "documents": [DOC], **IDENTITY, **fields}
    step = local(name, "participant.invalid", cmd, fail(72))
    return schedule(name, (*begin(name), step, read(name, False), end()), profile=profile, member=member)


def read_only():
    db = "participant_read_then_write"
    ns = db + "." + COLL

    def result(is_read_only, reply):
        return replace(reply, fields={**reply.fields, "readOnly": is_read_only,
                                      "additionalParticipants": IfPresent([])})

    # Open the session on the router. The participant connection starts
    # with a separate internal handshake. Never send participant markers
    # or the uncommitted write to the router.
    create, session = begin(db)
    steps = [create, session, sample_markers.internal_client()]
    first = {"find": COLL, **BASE, "startTransaction": True, "readConcern": {"level": "majority"}}
    add = {"insert": COLL, "documents": [DOC], **BASE}
    for request, answer in ((first, result(True, cursor([], ns))), (add, result(False, ok(n=1))),
                            ({"find": COLL, **BASE}, result(False, cursor([DOC], ns)))):
        steps.append(replace(local(db, "participant.read_only", request, answer), on_member=True))
    steps.append(admin("participant.resolve", {"commitTransaction": 1, **BASE, "writeConcern": MAJORITY},
                       ok(), member=True))
    routed = read(db, True)
    public = replace(routed.expect, absent=(*routed.expect.absent, "lastCommittedOpTime", "readOnly",
                                            "additionalParticipants"))
    steps.extend((replace(routed, rules=(*routed.rules, "shared.no_forward"), expect=public), end()))
    return History(db, tuple(steps), replica.ROUTER)


def histories():
    from . import declared_shared as types
    yield read_only()
    for count in (0, 1):
        for commit in (False, True):
            plan = attempt(count, commit)
            yield types.before(plan, types.PARTICIPANT, COUNTER, command="insert") if count and commit else plan
    yield resume_cursor()
    for coordinator in (False, True):
        plan = participant(coordinator)
        yield types.before(plan, types.PARTICIPANT, CONTINUE, "coordinator") if coordinator else plan
    yield rejected("no_auto", {CONTINUE: True})
    yield rejected("false", {CONTINUE: False, "autocommit": False})
    yield rejected("both", {"startTransaction": True, CONTINUE: True, "autocommit": False})
    yield rejected("replica", {"startTransaction": True, "autocommit": False, COUNTER: 0})
    for member in (False, True):
        yield rejected("counter_" + str(int(member)), {COUNTER: 0}, profile=replica.ROUTER, member=member)
